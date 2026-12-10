//! Exploration sites mechanics.
//! Shared exploration state and data sources are documented in the parent module.

use infinity_core::time::{filetime_ticks_from_seconds, filetime_now, minutes_to_seconds, seconds_to_ms, now_ms};
use super::*;
use infinity_core::consts::{CATEGORY_ENTITY, FACTION_BLOOD_RAIDER_COVENANT, FACTION_SANSHAS_NATION, FACTION_SERPENTIS};
use crate::space::system::npc_sleep::NpcSpawnOrigin;


// ---------------------------------------------------------------- site content


/// NPC group name prefixes of a faction's site rats.
pub(super) fn rat_prefix(faction: i64) -> &'static str {
    match faction {
        FACTION_GURISTAS => "Asteroid Guristas",
        FACTION_ANGEL_CARTEL => "Asteroid Angel Cartel",
        FACTION_BLOOD_RAIDER_COVENANT => "Asteroid Blood Raiders",
        FACTION_SANSHAS_NATION => "Asteroid Sansha's Nation",
        FACTION_SERPENTIS => "Asteroid Serpentis",
        _ => "Asteroid Rogue Drone",
    }
}


/// A live dungeon site may own a sleepable encounter group. The actor proves
/// actual surviving membership; the site index only proves the owning site
/// remains active. Hack-response groups use the same rule as combat groups.
pub(crate) fn npc_sleep_origin_matches(system: i64, site_id: i64) -> bool {
    state().sites.get(&site_id).is_some_and(|site|
        site.system == system && site.wormhole.is_none() && site.dungeon_id.is_some()
            && site.npcs.as_ref().is_some_and(|npcs| !npcs.is_empty()))
}

/// Both combat sites and mined-out fields linger and replace after their group
/// clears. `origin` marks a live, non-empty NPC group for the in-process sleep
/// store in the same actor turn; a refused mark keeps the strict blocker and
/// rolls nothing back. Long-lived callbacks hold only a `Weak<World>`: the
/// deferred replacement upgrades it only when it actually runs, so a sleeping
/// payload never forms a strong World reference cycle.
pub(super) fn track_site_clearance(db: Db, world: Arc<World>, site_id: i64, system: i64, members: Vec<i64>, origin: Option<NpcSpawnOrigin>) {
    let weak = Arc::downgrade(&world);
    let completion_db = db.clone();
    let completion_world = Arc::downgrade(&world);
    world.post(system, move |s| {
        let group = s.spawn_group(members, move |s| {
            let completed_at = filetime_now();
            s.defer(async move {
                let Some(world) = completion_world.upgrade() else { return };
                if let Err(error) = super::upgrades::complete_at(&completion_db, &world, site_id, completed_at).await {
                    warn!(site_id, ?error, "upgrade resource site completion");
                }
            });
            s.schedule(seconds_to_ms(infinity_config::game().npc.cleared_site_linger_secs as f64), move |s| {
                s.defer(async move {
                    let Some(world) = weak.upgrade() else { return };
                    if let Err(e) = replace_site(&db, &world, site_id).await {
                        warn!(target: "infinity_server::services::exploration::sites", "replacing site {site_id}: {}", err_text(e));
                    }
                });
            });
        });
        if let Some(origin) = origin {
            if s.group_remaining(group) != 0 && !s.mark_npc_group_sleepable(group, origin) {
                warn!(target: "infinity_server::services::exploration::sites", system, site_id, group, "site NPC group refused sleep marking");
            }
        }
    });
}

/// Put one hostile NPC of each of `groups` (a random type of the group) in space for
/// `faction`, between `spread.0` and `spread.1` metres from `center`.
pub(super) async fn spawn_rats(db: &Db, world: &Arc<World>, system: i64, center: infinity_core::vector::V3, faction: i64, groups: &[String], spread: (f64, f64)) -> Result<Vec<i64>, CallError> {
    let corp = world.sde().factions.get(faction).and_then(|f| f.corporation_id).unwrap_or(1000127);
    let ms = now_ms();
    let mut spawned = vec![];
    for group in groups {
        let candidates: Vec<_> = world.sde().types.iter().filter(|t| {
            t.group_id.and_then(|id| world.sde().types.group(id))
                .is_some_and(|g| g.category_id == Some(CATEGORY_ENTITY) && g.name.as_deref() == Some(group.as_str()))
        }).collect();
        let Some(r) = pick(&candidates) else { continue };
        let d = spread.0 + rand01() * (spread.1 - spread.0);
        let v = rand_dir();
        let pos = [center[0] + v[0] * d, center[1] + v[1] * d * 0.3, center[2] + v[2] * d];
        let id = crate::services::combat::npc::spawn(db, world, system, r, corp, pos, ms, Some(crate::space::HOSTILE_TO_ALL)).await?;
        spawned.push(id);
    }
    Ok(spawned)
}

// ---------------------------------------------------------------- belt rats

/// Belt rat hull classes by security: a few frigates in high-sec, up to battleships in null.
pub(super) fn belt_classes(security: f64) -> &'static [&'static str] {
    if security >= 0.45 {
        &["Frigate", "Frigate", "Destroyer"]
    } else if security > 0.0 {
        &["Frigate", "Destroyer", "Cruiser", "Cruiser"]
    } else {
        &["Cruiser", "BattleCruiser", "BattleCruiser", "Battleship"]
    }
}
/// A finished site leaves (with any containers) and one of the same kind appears
/// elsewhere in the system.
pub(super) async fn replace_site(db: &Db, world: &World, site_id: i64) -> Result<(), CallError> {
    if state().sites.get(&site_id).is_some_and(|site| site.run.instance.is_some()) { return Ok(()); }
    if super::upgrades::cleared(db, world, site_id).await? { return Ok(()); }
    let Some(old) = state().sites.get(&site_id).cloned() else { return Ok(()) };
    let system = old.system;
    let has_resources = old.mining_field().is_some() || if old.dungeon_id.is_some() {
        dungeons::definition(&old)?.rooms.iter().any(|room| room.objects.iter().any(|object|
            object.role == crate::lua::content::exploration_dungeons::ObjectRole::Resource))
    } else { false };
    let _settlement = if has_resources { Some(infinity_economy::market::lock().await) } else { None };
    let info = system_info(world.sde(), system)?;
    let mut taken: HashSet<String> = system_sites(system).into_iter().filter(|s| s.id != site_id).map(|s| s.target).collect();
    let id = infinity_storage::dao::exploration::next_site_id(db).await.map_err(db_err)?;
    let new = if let Some(field) = old.mining_field() {
        mining_site(id, world.sde(), system, &info, field, &mut taken)?
    } else if old.is_hack_site() {
        hack_site(id, world.sde(), system, &info, old.strength_attr == STRENGTH_MAGNETOMETRIC, &mut taken)?
    } else {
        combat_site(id, world.sde(), system, &info, old.kind, &mut taken)?
    };
    enum Replacement { Apply(Site, Option<Site>, Vec<i64>) }
    crate::progress::leaf_effect!(Replacement);
    db.transaction(
        move |tx, outbox: &mut Outbox<Replacement>| {
            let (old, new) = (old.clone(), new.clone());
            Box::pin(async move {
                delete_site(tx, old.id).await?;
                for id in old.containers.iter().flatten() {
                    infinity_storage::dao::exploration::delete_container(tx, *id).await.map_err(db_err)?;
                }
                let resources = if has_resources {
                    infinity_storage::dao::asteroids::delete_field(tx, system, old.id).await.map_err(db_err)?
                } else { Vec::new() };
                if let Some(site) = &new {
                    save_site(tx, site).await?;
                }
                outbox.operation(Replacement::Apply(old, new, resources));
                Ok(())
            })
        },
        |(), outbox: Outbox<Replacement>| async move {
            for effect in outbox.into_entries() {
                match effect {
                    Effect::Notification(notification) => notification.dispatch(world, None)?,
                    Effect::Operation(Replacement::Apply(old, new, resources)) => {
                        info!(target: "infinity_server::services::exploration::sites", "site {} in {system} done", old.target);
                        state().sites.remove(&old.id);
                        if let Some(site) = &new {
                            state().sites.insert(site.id, site.clone());
                            dungeons::install_regions(world, site).await?;
                        }
                        broadcast_sites(world, system, new.as_slice(), std::slice::from_ref(&old)).await;
                        world.with(system, move |actor| {
                            actor.remove_asteroid_field(old.id, &resources);
                            for id in old.containers.iter().flatten() { actor.remove_ball(*id); }
                            for ball in old.run.scenery.iter() { actor.remove_ball(ball.id); }
                            for id in old.npcs.iter().flatten() { actor.remove_ball(*id); }
                            // Region retirement follows every physical removal in the FIFO.
                            actor.remove_dungeon_regions(old.id);
                        }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("retiring site actor disappeared")))?;
                    }
                }
            }
            Ok(())
        },
    ).await
}

/// The wormhole age bucket (slimItem.wormholeAge: 0 new ... 3 about to close).
pub(super) fn wormhole_age(w: &Wormhole) -> i64 {
    let left = 1.0 - (filetime_now() - w.born) as f64 / (minutes_to_seconds(w.life_minutes) * FILETIME_SECOND as f64);
    match left {
        l if l > 0.5 => 0,
        l if l > 0.25 => 1,
        l if l > 0.05 => 2,
        _ => 3,
    }
}

/// slimItem.wormholeSize: 1.0 fresh, 0.7 reduced, 0.4 critical.
pub(super) fn wormhole_size(w: &Wormhole) -> f64 {
    match 1.0 - w.mass_used / w.mass_max.max(1.0) {
        l if l > 0.5 => 1.0,
        l if l > 0.1 => 0.7,
        _ => 0.4,
    }
}

/// appConst.WH_SLIM_MAX_SHIP_MASS_*
pub(super) fn jump_mass_class(jump_mass: f64) -> i64 {
    match jump_mass {
        m if m <= 5_000_000.0 => 1,
        m if m <= 62_000_000.0 => 2,
        m if m <= 1_000_000_000.0 => 3,
        _ => 4,
    }
}

pub(super) fn wormhole_ball(s: &Site, w: &Wormhole) -> Ball {
    Ball {
        id: s.id,
        type_id: w.type_id,
        owner_id: 1,
        corp_id: 1,
        alliance_id: -1,
        char_id: None,
        signature_radius: None,
        mode: MODE_RIGID,
        radius: 3000.0,
        mass: 1e34,
        max_vel: 0.0,
        agility: 1.0,
        speed_fraction: 0.0,
        pos: s.pos,
        vel: [0.0; 3],
        old_pos: s.pos, old_vel: [0.0; 3], segment_acceleration: None,
        goto: [0.0; 3],
        follow_id: 0,
        follow_range: 0.0,
        free: false,
        global: false,
        massive: false,
        interactive: false,
        warp: crate::space::WarpState::default(),
        last_ms: now_ms(),
        interpolation_anchor_ms: 0,
        effect_stamp: 0,
        cloak: 0,
        cloak_until: 0,
        health: [1.0; 3],
        launcher: 0,
        slim: vec![
            ("wormholeSize", Value::Float(wormhole_size(w))),
            ("wormholeAge", Value::Int(wormhole_age(w))),
            ("maxShipJumpMass", Value::Int(jump_mass_class(w.jump_mass))),
            ("otherSolarSystemClass", Value::Int(w.dest_class)),
            ("nebulaType", Value::Int(w.nebula)),
            ("isDestTriglavian", Value::Bool(false)),
        ],
    }
}

async fn connection_gate(key: i64) -> tokio::sync::OwnedMutexGuard<()> {
    let gate = {
        let mut st = state();
        if let Some(gate) = st.wormhole_gates.get(&key).and_then(std::sync::Weak::upgrade) {
            gate
        } else {
            st.wormhole_gates.retain(|_, gate| gate.strong_count() != 0);
            let gate = Arc::new(tokio::sync::Mutex::new(()));
            st.wormhole_gates.insert(key, Arc::downgrade(&gate));
            gate
        }
    };
    gate.lock_owned().await
}

/// A connection admission follows the original transfer worker through its
/// checkpoint, commit and publication. The actor freezes effective fitted mass
/// immediately before beginning the condition transition, not before animation.
#[derive(Clone)]
pub(crate) struct WormholeTransit {
    site: i64,
    other: i64,
    character: i64,
    mass: f64,
    _gate: Arc<tokio::sync::OwnedMutexGuard<()>>,
}

pub(crate) struct CommittedWormhole {
    sites: Vec<Site>,
    collapsed: bool,
}

impl WormholeTransit {
    pub(crate) fn site_id(&self) -> i64 { self.site }

    pub(crate) async fn admit(site: i64, character: i64) -> Result<Self, CallError> {
        let key = connection(site).ok_or_else(|| notify_error(messages::WORMHOLE_COLLAPSED))?;
        let gate = connection_gate(key).await;
        let other = state().sites.get(&site).and_then(|s| s.wormhole.as_ref().map(|w| w.other))
            .ok_or_else(|| notify_error(messages::WORMHOLE_COLLAPSED))?;
        Ok(Self { site, other, character, mass: 0.0, _gate: Arc::new(gate) })
    }

    pub(crate) fn capture(&mut self, system: &mut crate::space::System, ship: i64) -> Result<(), CallError> {
        self.mass = system.with_combat_fit(ship, |fit, key, _|
            fit.dogma.value(key, infinity_core::consts::dogma::ATTR_MASS))
            .filter(|mass| mass.is_finite() && *mass > 0.0)
            .ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))?;
        if polarization(self.character, self.site).is_some() {
            return Err(notify_error(messages::WORMHOLE_POLARIZED_FOR_SHIP));
        }
        Ok(())
    }

    pub(crate) async fn write(&self, tx: &(impl Executor + ?Sized)) -> Result<CommittedWormhole, CallError> {
        let refuse = || notify_error(messages::WORMHOLE_COLLAPSED);
        let mut sites = Vec::with_capacity(2);
        for id in [self.site.min(self.other), self.site.max(self.other)] {
            let row = infinity_storage::dao::exploration::lock_site(tx, id).await.map_err(db_err)?.ok_or_else(refuse)?;
            sites.push(site_from_row(row));
        }
        let now = filetime_now();
        for site in &sites {
            let w = site.wormhole.as_ref().ok_or_else(refuse)?;
            if w.other != if site.id == self.site { self.other } else { self.site }
                || w.mass_used >= w.mass_max
                || now >= w.born + filetime_ticks_from_seconds(minutes_to_seconds(w.life_minutes) as i64) {
                return Err(refuse());
            }
            if self.mass > w.jump_mass {
                return Err(notify_error(messages::wormhole_mass_limit(kg_to_tonnes(w.jump_mass))));
            }
        }
        if polarization(self.character, self.site).is_some() {
            return Err(notify_error(messages::WORMHOLE_POLARIZED_FOR_SHIP));
        }
        let mut collapsed = false;
        for site in &mut sites {
            let w = site.wormhole.as_mut().ok_or_else(refuse)?;
            if !infinity_storage::dao::exploration::spend_wormhole_mass(tx, site.id, w.other, w.mass_used, self.mass, now).await.map_err(db_err)? {
                return Err(refuse());
            }
            w.mass_used += self.mass;
            collapsed |= w.mass_used >= w.mass_max;
        }
        if collapsed {
            infinity_storage::dao::exploration::delete_sites(tx, &mut vec![self.site, self.other]).await.map_err(db_err)?;
        }
        Ok(CommittedWormhole { sites, collapsed })
    }

    pub(crate) async fn publish(&self, world: &World, committed: CommittedWormhole) {
        let CommittedWormhole { sites, collapsed } = committed;
        {
            let mut st = state();
            st.polarized.insert((self.character, self.site.min(self.other)), filetime_now() + POLARIZATION_SECS * FILETIME_SECOND);
            for site in &sites {
                if collapsed { st.sites.remove(&site.id); }
                else if let Some(current) = st.sites.get_mut(&site.id) { current.wormhole = site.wormhole.clone(); }
            }
        }
        for site in sites {
            if collapsed {
                world.destroy_ball(site.system, site.id).await;
                broadcast_sites(world, site.system, &[], &[site]).await;
            } else if let Some(w) = &site.wormhole {
                let size = wormhole_size(w);
                world.with(site.system, move |s| s.publish_slim_field(site.id, "wormholeSize", Some(Value::Float(size)))).await;
            }
        }
    }
}

/// A cold bulk query can overlap a committed collapse. Re-read that endpoint
/// under the same connection gate before exposing it in the process index.
pub(super) async fn load_wormhole_site(db: &Db, site: &Site) -> Result<(), CallError> {
    let Some(w) = &site.wormhole else { return Ok(()) };
    let _gate = connection_gate(site.id.min(w.other)).await;
    if let Some(row) = infinity_storage::dao::exploration::lock_site(db, site.id).await.map_err(db_err)? {
        state().sites.insert(site.id, site_from_row(row));
    }
    Ok(())
}

/// Restore only the current indexed endpoint, never a cold loader's stale row.
pub(super) async fn restore_wormhole_ball(world: &World, site_id: i64) -> Result<(), CallError> {
    let Some(key) = connection(site_id) else { return Ok(()) };
    let _gate = connection_gate(key).await;
    let current = state().sites.get(&site_id).cloned();
    if let Some(site) = current {
        if let Some(w) = &site.wormhole {
            if site.in_space {
                world.add_ship(site.system, wormhole_ball(&site, w)).await.map_err(CallError::Internal)?;
            }
        }
    }
    Ok(())
}

/// Put a wormhole site's wormhole in space (once).
pub(super) async fn ensure_wormhole_ball(db: &Db, world: &World, site_id: i64) -> Result<(), CallError> {
    let Some(key) = connection(site_id) else { return Ok(()) };
    let _gate = connection_gate(key).await;
    let Some((site, w)) = ({
        let mut st = state();
        st.sites.get_mut(&site_id).filter(|s| !s.in_space).and_then(|s| {
            s.in_space = true;
            s.wormhole.clone().map(|w| (s.clone(), w))
        })
    }) else {
        return Ok(());
    };
    world.add_ship(site.system, wormhole_ball(&site, &w)).await.map_err(CallError::Internal)?;
    persist(db, site_id).await
}
pub(super) fn connection(site: i64) -> Option<i64> {
    state().sites.get(&site).and_then(|s| s.wormhole.as_ref().map(|w| site.min(w.other)))
}

/// wormholeMgr.GetWormholePolarization(wormholeID) -> (endTime, duration) while the pilot
/// can't jump this connection again (spacecomponents jumpPolarization), else None.
pub(super) fn polarization(char_id: i64, site: i64) -> Option<(i64, i64)> {
    let connection = connection(site)?;
    let until = *state().polarized.get(&(char_id, connection))?;
    (until > filetime_now()).then_some((until, POLARIZATION_SECS * FILETIME_SECOND))
}
/// wormholeMgr.WormholeJump(wormholeID): through to the other side, next to its K162.
pub(super) async fn wormhole_jump(c: &mut Client, wormhole_id: i64) -> CallResult {
    let (Some(system), Some(ship), Some(char_id)) = (c.session.int("solarsystemid"), c.session.int("shipid"), c.session.int("charid")) else {
        return Ok(Value::None);
    };
    let Some((site, w)) = state().sites.get(&wormhole_id).and_then(|s| s.wormhole.clone().map(|w| (s.clone(), w))) else {
        return Err(notify_error(messages::WORMHOLE_COLLAPSED));
    };
    if site.system != system { return Err(notify_error(messages::WORMHOLE_COLLAPSED)); }
    let Some(gap) = c.world.with(system, move |s| {
        let (me, hole) = (s.ball(ship)?, s.ball(wormhole_id)?);
        Some(dist(me.position_at(s.now_ms()), hole.position_at(s.now_ms())) - hole.radius as f64 - me.radius as f64)
    }).await.flatten() else { return Ok(Value::None) };
    if gap > WORMHOLE_JUMP_RANGE {
        return Err(CallError::User { msg: messages::MSG_NOT_CLOSE_ENOUGH_TO_JUMP.into(), dict: vec![("maxdist".into(), Value::Int(WORMHOLE_JUMP_RANGE as i64))] });
    }
    if polarization(char_id, wormhole_id).is_some() {
        return Err(notify_error(messages::WORMHOLE_POLARIZED_FOR_SHIP));
    }
    // The far side: its K162 (or the hole this K162 answers) goes into space now.
    ensure_loaded(&c.db, &c.world, w.dest_system).await?;
    ensure_wormhole_ball(&c.db, &c.world, w.other).await?;
    let Some(exit) = state().sites.get(&w.other).map(|s| s.pos) else { return Err(notify_error(messages::WORMHOLE_COLLAPSED)) };
    let pos = offset(exit, 4000.0 + rand01() * 2000.0);
    let jump = crate::services::ship::Jump { through: wormhole_id, source_gate: None, guid: "effects.JumpOutWormhole", other_type: Some(w.dest_class), dest_system: w.dest_system, pos };
    crate::services::ship::jump_out_and_arrive(c, system, ship, char_id, jump).await?;
    info!(target: "infinity_server::services::exploration::sites", user = c.login.user_id, "ship {ship} jumped wormhole {} ({system} -> {})", site.target, w.dest_system);
    Ok(Value::None)
}

/// A wormhole connection closes: both ends leave space and the scanners.
pub(super) async fn collapse(db: &Db, world: &World, site_id: i64) -> Result<(), CallError> {
    let Some(key) = connection(site_id) else { return Ok(()) };
    let _gate = connection_gate(key).await;
    let (ids, sites) = {
        let st = state();
        let other = st.sites.get(&site_id).and_then(|s| s.wormhole.as_ref().map(|w| w.other));
        let ids: Vec<_> = std::iter::once(site_id).chain(other).collect();
        let (first, second) = match other {
            Some(other) if other != site_id => (site_id.min(other), Some(site_id.max(other))),
            _ => (site_id, None),
        };
        let sites: Vec<_> = std::iter::once(first).chain(second).filter_map(|id| st.sites.get(&id).cloned()).collect();
        (ids, sites)
    };
    enum Collapse { Remove(Vec<Site>) }
    crate::progress::leaf_effect!(Collapse);
    db.transaction(
        move |tx, outbox: &mut Outbox<Collapse>| {
            let (mut ids, sites) = (ids.clone(), sites.clone());
            Box::pin(async move {
                infinity_storage::dao::exploration::delete_sites(tx, &mut ids).await.map_err(db_err)?;
                outbox.operation(Collapse::Remove(sites));
                Ok(())
            })
        },
        |(), outbox: Outbox<Collapse>| async move {
            for effect in outbox.into_entries() {
                match effect {
                    Effect::Notification(notification) => notification.dispatch(world, None)?,
                    Effect::Operation(Collapse::Remove(sites)) => for s in sites {
                        state().sites.remove(&s.id);
                        info!(target: "infinity_server::services::exploration::sites", "wormhole {} in {} collapsed", s.target, s.system);
                        if s.in_space {
                            world.destroy_ball(s.system, s.id).await;
                        }
                        broadcast_sites(world, s.system, &[], &[s]).await;
                    },
                }
            }
            Ok(())
        },
    ).await
}

/// Close wormholes past their lifetime (checked whenever a pilot registers).
pub(super) async fn expire_wormholes(db: &Db, world: &World) -> Result<(), CallError> {
    let now = filetime_now();
    let dead: Vec<i64> = state()
        .sites
        .values()
        .filter(|s| s.wormhole.as_ref().is_some_and(|w| now - w.born > filetime_ticks_from_seconds(minutes_to_seconds(w.life_minutes) as i64)))
        .map(|s| s.id)
        .collect();
    for id in dead {
        collapse(db, world, id).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------- hackable containers


pub(super) fn site_ball(id: i64, type_id: i32, pos: infinity_core::vector::V3, radius: f32, security_state: Option<i64>) -> Ball {
    Ball {
        id,
        type_id,
        owner_id: 1,
        corp_id: 1,
        alliance_id: -1,
        char_id: None,
        signature_radius: None,
        mode: MODE_RIGID,
        radius,
        mass: 1e34,
        max_vel: 0.0,
        agility: 1.0,
        speed_fraction: 0.0,
        pos,
        vel: [0.0; 3],
        old_pos: pos, old_vel: [0.0; 3], segment_acceleration: None,
        goto: [0.0; 3],
        follow_id: 0,
        follow_range: 0.0,
        free: false,
        global: false,
        massive: true,
        interactive: false,
        warp: crate::space::WarpState::default(),
        last_ms: now_ms(),
        interpolation_anchor_ms: 0,
        effect_stamp: 0,
        cloak: 0,
        cloak_until: 0,
        health: [1.0; 3],
        launcher: 0,
        // hackingcommon.hackingConstants.hackingState*: secure, being hacked, hacked
        slim: security_state.map_or_else(Vec::new, |state| vec![("hackingSecurityState", Value::Int(state))]),
    }
}


pub(super) fn select_loot<T>(mut rows: Vec<T>, limit: usize, eligible: impl Fn(&T) -> bool, mut random: impl FnMut() -> f64) -> Vec<T> {
    rows.retain(eligible);
    let count = limit.min(rows.len());
    for i in 0..count {
        let j = i + (random() * (rows.len() - i) as f64) as usize;
        rows.swap(i, j);
    }
    rows.truncate(count);
    rows
}


#[cfg(all(test, feature = "tests-content"))]
mod tests;

#[cfg(all(test, feature = "tests-content", feature = "tests-ships"))]
mod wormhole_tests;
