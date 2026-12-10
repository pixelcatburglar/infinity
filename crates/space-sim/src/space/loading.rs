//! Cold loading of a solar system into a running actor.
//!
//! Builds the `System` state the client sees in its initial scene
//! (`eve/client/script/remote/michelle.py`): SDE celestials and stargate jump
//! rows, drone specs and persistent unpiloted hulls restored from game items,
//! mobile deployables recovered from their durable lifecycle, and asteroid
//! batches prepared inside the load transaction. Loading runs once when a
//! system starts; there is no second initialization path or live refresh.
//! Persistent debris, including legacy containers without lifecycle rows, shares
//! the position snapshot registration so in-place movement survives restoration.
//! Space agents restore committed scene identities and positions, never inventory.
use infinity_core::time::{now_ms};
use super::*;
use marshal::{DbRowDescriptor, DbType};
use tracing::info;

impl World {
    /// Prove that no actor handle, including a retiring tombstone, exists.
    pub(crate) fn require_cold_system(&self, system_id: i64) -> Result<()> {
        if infinity_core::poison::lock_or_exit(self.systems.lock()).contains_key(&system_id) {
            anyhow::bail!("space actor is present or retiring");
        }
        Ok(())
    }

    /// Start the destination before removing a jumping ship from its source.
    /// Construction is serialized with the live-handle check.
    pub async fn system(&self, system_id: i64) -> Result<()> {
        let admission = self.admission(system_id).map_err(|error| anyhow::anyhow!(error))?;
        if self.running(system_id).is_some() { return Ok(()); }
        let market = infinity_economy::market::lock().await;
        admission.check().map_err(|error| anyhow::anyhow!(error))?;
        self.system_locked(system_id, &market).await
    }

    /// Load a system while the caller holds the existing market guard.
    pub(crate) async fn system_locked(&self, system_id: i64, _market: &infinity_economy::market::economy_lock::Guard) -> Result<()> {
        if self.running(system_id).is_some() { return Ok(()); }
        {
            let systems = infinity_core::poison::lock_or_exit(self.systems.lock());
            match systems.get(&system_id) {
                Some(handle) if handle.state.failed() => return Err(containment::ActorRetiring.into()),
                Some(handle) if handle.is_closed() && !handle.is_stopping() => return Err(containment::ActorRetiring.into()),
                _ => {}
            }
        }
        let stopping = {
            let systems = infinity_core::poison::lock_or_exit(self.systems.lock());
            systems.get(&system_id).filter(|h| h.is_closed() && h.is_stopping()).cloned()
        };
        if let Some(handle) = stopping { handle.wait_exited().await?; }
        let scope = crate::services::inventory::reachability::ColdScope::new(self, system_id, _market)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        let mut deployables = System::prepare_cold_deployables(&scope).await?;
        self.load_bounty_batches(_market).await?;
        let bounty_rows = crate::dao::npc_bounties::in_system(&self.db, system_id).await?;
        let restored = crate::services::drones::inventory::restore_specs(&self.db, self.sde.clone(), system_id).await
            .map_err(|error| match error {
                infinity_service::call::CallError::Internal(error) => error,
                infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
            })?;
        let mut persistent_ships = self.restore_persistent_ships(system_id).await?;
        let restored_fighter_rows = infinity_storage::dao::items::fighters::positioned(&self.db, system_id).await?;
        let space_agents = infinity_storage::dao::space_agents::list_for_system(&self.db, system_id).await?
            .iter().map(|location| agents::ball(&self.sde, location)).collect::<Result<Vec<_>>>()?;
        let (sovereignty, policies, indices) = sovereignty::cold(self, system_id).await?;
        let mut skyhooks = crate::services::skyhooks::recovery::cold(self, system_id).await
            .map_err(|error| anyhow::anyhow!("cold skyhook projection: {error:?}"))?;
        let mut mercenary_dens = crate::services::mercenary_dens::recovery::cold(self, system_id).await
            .map_err(|error| anyhow::anyhow!("cold mercenary den projection: {error:?}"))?;
        let upgrade_snapshot = crate::services::sov_upgrades::recovery::for_system(&self.db, self, system_id).await
            .map_err(|error| anyhow::anyhow!("cold upgrade source: {error:?}"))?;
        let dungeon_scene = crate::services::exploration::dungeons::cold::prepare(&self.db, &self.sde, system_id).await
            .map_err(|error| anyhow::anyhow!("cold dungeon content: {error:?}"))?;
        let inputs = Arc::new(asteroids::cold_inputs(&self.sde, system_id).map_err(|error| match error {
            infinity_service::call::CallError::Internal(error) => error,
            infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
        })?);
        let now = infinity_core::time::filetime_now();
        let asteroid_batch = self.db.transaction::<_, _, infinity_service::call::CallError, crate::db::outbox::Outbox<()>, _, _, _>(
            |tx, _| {
                let inputs = inputs.clone();
                let sde = self.sde.clone();
                Box::pin(async move { asteroids::prepare(tx, &sde, system_id, now, &inputs).await })
            },
            |batch, _| async move { Ok(batch) },
        ).await.map_err(|error| match error {
            infinity_service::call::CallError::Internal(error) => error,
            infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
        })?;
        // Transient NPC wreck ID reservation: one committed block must be in
        // hand before the actor exists; an error or unknown commit burns the
        // whole block and fails this load rather than publish a partial pool.
        let npc_wreck_ids = self.db.transaction::<_, _, infinity_service::call::CallError, crate::db::outbox::Outbox<()>, _, _, _>(
            |tx, _| {
                let block = infinity_config::game().combat.npc_wreck_id_block_size;
                Box::pin(async move {
                    infinity_storage::dao::items::npc_loot::reserve_ids(tx, block).await.map_err(infinity_service::call::CallError::from)
                })
            },
            |ids, _| async move { Ok::<Vec<i64>, infinity_service::call::CallError>(ids) },
        ).await.map_err(|error| match error {
            infinity_service::call::CallError::Internal(error) => error,
            infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
        })?;
        let cold = crate::services::crimewatch::law::LawCold::acquire(self).await;
        let sleeping_waves = {
            let sleeping = infinity_core::poison::lock_or_exit(self.sleeping_npcs.lock());
            let mut waves = Vec::new();
            if let Some(payload) = sleeping.get(&system_id) {
                for (&group_id, group) in &payload.groups {
                    let Some(crate::space::system::npc_sleep::NpcSpawnOrigin::Exploration(site_id)) = group.origin else { continue };
                    let mut members = Vec::new();
                    for (&id, groups) in &payload.member_groups {
                        if !groups.contains(&group_id) { continue; }
                        let ball = payload.survivors.iter().find(|ball| ball.id == id)
                            .ok_or_else(|| anyhow::anyhow!("sleeping activity group has no body"))?;
                        if !payload.brains.contains_key(&id) || !payload.actor_combat.contains_key(&id) {
                            anyhow::bail!("sleeping activity group has no brain or condition");
                        }
                        members.push((id, ball.type_id));
                    }
                    waves.push(crate::services::exploration::dungeons::cold::SleepingWave { site_id, members });
                }
            }
            waves
        };
        let dungeon_npcs = crate::services::exploration::dungeons::cold::prepare_npcs(
            &self.db, self, self.weak.clone(), system_id, &cold, &sleeping_waves).await
            .map_err(|error| anyhow::anyhow!("cold dungeon NPC preparation: {error:?}"))?;
        for ship in &mut persistent_ships {
            crate::services::ship::balls::bind_law(ship, self, &cold).await.map_err(|error| match error {
                infinity_service::call::CallError::Internal(error) => error,
                infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
            })?;
        }
        let mut drone_laws = Vec::with_capacity(restored.len());
        for prepared in &restored {
            let inputs = crate::services::ship::balls::law_inputs(self, prepared.ball.owner_id, prepared.ball.type_id, &cold).await.map_err(|error| match error {
                infinity_service::call::CallError::Internal(error) => error,
                infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
            })?;
            drone_laws.push(inputs);
        }
        for deployable in &mut deployables {
            deployable.bind_law(self, &cold).await.map_err(|error| match error {
                infinity_service::call::CallError::Internal(error) => error,
                infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
            })?;
        }
        for skyhook in &mut skyhooks {
            skyhook.bind_law(self, &cold).await.map_err(|error| anyhow::anyhow!("cold skyhook law: {error:?}"))?;
        }
        for den in &mut mercenary_dens {
            den.bind_law(self, &cold).await.map_err(|error| anyhow::anyhow!("cold mercenary den law: {error:?}"))?;
        }
        // Persistent debris roots (GM containers, salvage leftovers and any
        // other positioned loot root) resolve fully before the systems guard:
        // every database read finishes here so the locked install below is a
        // purely synchronous ball insert. A root that already owns a durable
        // lifecycle row (depot ejected cans, depots and disruptors) belongs
        // to the deployable terminal's own kind/expiry/pending authority, so
        // this debris path never re-publishes it as a legacy ball; the
        // exclusion is the `space_item_state` identity alone, never the type.
        let lifecycle_roots: std::collections::HashSet<i64> = infinity_storage::dao::items::space_items::in_system(&self.db, system_id)
            .await?.into_iter().map(|row| row.item_id).collect();
        let mut debris = Vec::new();
        let roots = infinity_storage::dao::items::loot_rights::positioned_roots(&self.db, system_id).await?;
        let root_ids: Vec<_> = roots.iter().map(|root| root.item_id).collect();
        let lifecycles = infinity_storage::dao::items::persistent_debris::by_roots(&self.db, &root_ids).await?;
        let now = infinity_core::time::filetime_now();
        for root in roots {
            if lifecycle_roots.contains(&root.item_id) { continue; }
            let lifecycle = lifecycles.get(&root.item_id);
            if lifecycle.is_some_and(|meta| meta.expires_at <= now) { continue; }
            let Some(group) = self.sde.types.get(root.type_id).and_then(|ty| ty.group_id) else { continue };
            if !crate::services::crimewatch::loot::is_loot_rights_group(group)
                && !(group == infinity_core::consts::GROUP_BIOMASS
                    && lifecycle.is_some_and(|meta| meta.kind == infinity_storage::dao::items::persistent_debris::DebrisKind::Corpse)) { continue; }
            let ball = self.persistent_debris_ball(&root, lifecycle).await?;
            debris.push((root, ball));
        }
        {
            let systems = infinity_core::poison::lock_or_exit(self.systems.lock());
            match systems.get(&system_id) {
                Some(handle) if !handle.is_closed() => return Ok(()),
                Some(handle) if handle.state.failed() || !handle.is_stopping() => return Err(containment::ActorRetiring.into()),
                Some(_) => anyhow::bail!("space actor stop in progress"),
                None => {}
            }
        }
        let tick = now_ms();
        let mut system = System::new(system_id, self.pilots.clone(), tick);
        system.ship_locks = Some(self.ship_locks.clone());
        system.progress_registry = self.progress_registry.clone();
        system.world = self.weak.clone();
        system.projection_sde = Some(self.sde.clone());
        system.notice_hub = Some(self.notice_hub.clone());
        system.npc_wreck_install_ids(npc_wreck_ids);
        system.restore_bounties(&bounty_rows);
        for r in self.sde.map.celestials(system_id) {
            let Some(type_id) = r.type_id.and_then(|id| i32::try_from(id).ok()) else { continue };
            if self.sde.types.get(type_id).is_none() { continue; }
            let id = r.item_id;
            let pos: infinity_core::vector::V3 = [r.x.expect("NULL celestial x"), r.y.expect("NULL celestial y"), r.z.expect("NULL celestial z")];
            let group = r.group_id.unwrap_or(0) as i32;
            let category = r.group_id.and_then(|id| i32::try_from(id).ok())
                .and_then(|id| self.sde.types.group(id)).and_then(|g| g.category_id).unwrap_or(0);
            let radius = self.sde.celestial_radius(r);
            let owner = self.sde.map.station(id).and_then(|s| s.owner_id).unwrap_or(1);
            if let Some(point) = warpin::warp_in_point(id, category, group, pos, f64::from(radius)) {
                system.set_warp_in(id, point);
            }
            let mut slim = Vec::new();
            let gate = self.sde.map.stargate(id);
            if let (Some(dest_gate), Some(dest_sys)) = (gate.and_then(|g| g.dest_stargate_id), gate.and_then(|g| g.dest_solar_system_id)) {
                // A row: unpacked as (destGate, destSystem) by subwaySvc.GetPriorityLoads,
                // read as .toCelestialID / .locationID elsewhere.
                let jump = DbRowDescriptor::new([("toCelestialID", DbType::I4), ("locationID", DbType::I4)])
                    .row(&[Value::Int(dest_gate), Value::Int(dest_sys)]);
                slim.push(("jumps", Value::list([jump])));
                // clientControllerRegistry.StargateSetup indexes these (stage, maximum) pairs.
                let pair = || Value::tuple([Value::Int(0), Value::Int(1)]);
                slim.push(("destinationCorruptionStageAndMaximum", pair()));
                slim.push(("localCorruptionStageAndMaximum", pair()));
                slim.push(("destinationSuppressionStageAndMaximum", pair()));
                slim.push(("localSuppressionStageAndMaximum", pair()));
            }
            system.insert(
                Ball {
                    id,
                    type_id,
                    owner_id: owner,
                    corp_id: owner,
                    alliance_id: -1,
                    char_id: None,
                    signature_radius: None,
                    mode: MODE_RIGID,
                    radius,
                    mass: CELESTIAL_STATIC_MASS,
                    max_vel: 0.0,
                    agility: 1.0,
                    speed_fraction: 0.0,
                    pos,
                    vel: infinity_core::vector::V3::default(),
                    old_pos: pos,
                    old_vel: infinity_core::vector::V3::default(),
                    segment_acceleration: None,
                    goto: infinity_core::vector::V3::default(),
                    follow_id: 0,
                    follow_range: 0.0,
                    free: false,
                    global: true,
                    massive: true,
                    interactive: false,
                    warp: WarpState::default(),
                    last_ms: tick,
                    interpolation_anchor_ms: tick,
                    effect_stamp: 0,
                    cloak: 0,
                    cloak_until: 0,
                    health: [1.0; 3],
                    launcher: 0,
                    slim,
                },
            );
        }
        for ball in space_agents { system.insert(ball); }
        sovereignty::initialize(&mut system, sovereignty, policies, self.sovereignty_ready.clone(), indices)?;
        if let Some(snapshot) = upgrade_snapshot { upgrade_effects::recover(&mut system, snapshot); }
        let effects = crate::services::drones::worker::effects(self.db.clone(), self.weak.clone(), system_id);
        for (mut prepared, inputs) in restored.into_iter().zip(drone_laws) {
            let id = prepared.ball.id;
            let (corp, alliance) = crate::services::crimewatch::law::ball_affiliation(&inputs.owner);
            prepared.ball.corp_id = corp;
            prepared.ball.alliance_id = alliance;
            system.restore_drone(prepared, effects.clone());
            if let Some(membership) = system.combat_membership_generation(id) {
                system.bind_cold_law(id, membership, inputs);
            }
        }
        for ship in persistent_ships {
            if !system.contains(ship.ball.id) { ship.install(&mut system, |s, ball| s.add_persistent_ship(ball)); }
        }
        system.install_cold_deployables(deployables)?;
        for skyhook in skyhooks {
            skyhook.install(&mut system).map_err(|error| anyhow::anyhow!("cold skyhook installation: {error:?}"))?;
        }
        for den in mercenary_dens {
            den.install(&mut system).map_err(|error| anyhow::anyhow!("cold mercenary den installation: {error:?}"))?;
        }
        drop(scope);
        for row in restored_fighter_rows {
            let Some(fighter) = crate::services::fighters::prepare::restore_in_system(&self.db, &self.sde, system_id, row, &mut system).await.map_err(|error| anyhow::anyhow!("{error:?}"))? else { continue; };
            let mut slot = crate::space::fighters::InstallSlot::new(fighter);
            let (owner, type_id) = slot.identity().ok_or_else(|| anyhow::anyhow!("restored fighter has no identity"))?;
            let law = crate::services::ship::balls::law_inputs(self, owner, type_id, &cold).await.map_err(|error| match error {
                infinity_service::call::CallError::Internal(error) => error,
                infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
            })?;
            if !slot.attach_law(law) { anyhow::bail!("restored fighter law was not attached"); }
            crate::space::fighters::install(&mut system, &mut slot).map_err(|error| anyhow::anyhow!("committed fighter installation refused: {error:?}"))?;
        }
        info!(target: "infinity_server::space::loading", "loaded solar system {system_id} with {} celestials", system.balls().count());
        system.install_cold_asteroids(asteroid_batch);
        dungeon_scene.install(&mut system);
        let mut systems = infinity_core::poison::lock_or_exit(self.systems.lock());
        match systems.get(&system_id) {
            Some(handle) if !handle.is_closed() => return Ok(()),
            Some(handle) if handle.state.failed() || !handle.is_stopping() => return Err(containment::ActorRetiring.into()),
            Some(_) => anyhow::bail!("space actor stop in progress"),
            None => {}
        }
        let dungeon_rosters = dungeon_npcs.install(&mut system)
            .map_err(|error| anyhow::anyhow!("cold dungeon NPC installation: {error:?}"))?;
        {
            let mut sleeping = infinity_core::poison::lock_or_exit(self.sleeping_npcs.lock());
            if let Some(payload) = sleeping.get(&system_id) {
                if let Some(reason) = system.sleeping_npcs_install_blocked(payload) { return Err(anyhow::anyhow!("sleeping NPCs restore blocked: {reason}")); }
                let payload = sleeping.remove(&system_id).expect("verified payload");
                let survivors = payload.survivors.len();
                system.install_sleeping_npcs(payload);
                info!(target: "infinity_server::space::loading", "restored {survivors} sleeping NPCs in {system_id}");
            }
        }
        // The debris roots resolved before the systems guard install as the
        // same debris ball with their loot-rights tuple; roots without a
        // metadata row keep the legacy absent-tuple fallback and deleted
        // roots are never rebuilt.
        for (root, ball) in debris {
            system.register_persistent_position(root.item_id, root.pos);
            system.insert(ball);
        }
        crate::services::exploration::dungeons::cold::publish_rosters(dungeon_rosters);
        // Every restored ball lists at once; dynamic inserts queue births.
        system.commit_cold_scene();
        let handle = actor::start(system, system_id, Arc::downgrade(&self.systems), self.db.clone());
        systems.insert(system_id, handle);
        Ok(())
    }
}

impl System {
    /// Pre-publication NPC body admission uses the canonical NPC skin projection.
    pub(crate) fn install_cold_npc_ball(&mut self, ball: Ball) -> Result<()> {
        let id = ball.id;
        if self.contains(id) { anyhow::bail!("cold NPC identity conflict"); }
        let skin = ship_cosmetics::PreparedSkin::npc(&ball);
        self.insert(ball);
        let token = self.capture_ball(id).ok_or_else(|| anyhow::anyhow!("cold NPC body missing"))?;
        self.install_skin(token, skin);
        Ok(())
    }
}
