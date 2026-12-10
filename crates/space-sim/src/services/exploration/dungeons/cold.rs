//! Cold actor preparation is independent of the process-level exploration loaded
//! flag. Every new actor receives all bound room envelopes before publication;
//! in-process site/wave facts and the NPC sleep payload are not regenerated.
//! Wormhole indexing belongs to the connection-gated exploration loader, not
//! this market-held cold-dungeon boundary; taking its gates here would invert
//! the ordinary jump's connection-before-transfer lock order.
use super::*;

pub(crate) struct Prepared {
    regions: Vec<(i64, Vec<[V3; 2]>)>,
    balls: Vec<(i64, Ball)>,
}
impl Prepared {
    pub(crate) fn install(self, actor: &mut crate::space::System) {
        actor.install_cold_dungeon_scene(self.regions, self.balls);
    }
}

pub(crate) async fn prepare(db: &Db, sde: &Sde, system: i64) -> Result<Prepared, CallError> {
    let instances = infinity_storage::dao::dungeon_instances::for_system(db, system).await.map_err(db_err)?;
    if !state().loaded.contains(&system) {
        let rows = infinity_storage::dao::exploration::sites(db, system).await.map_err(db_err)?;
        for row in rows {
            let mut site = site_from_row(row);
            if site.wormhole.is_some() { continue; }
            if let Some(instance) = instances.iter().find(|instance| instance.site_id == site.id) {
                super::instances::restore(db, &mut site, instance.clone()).await?;
            }
            if site.dungeon_id.is_some() && site.content_version.is_none() {
                bind_new(&mut site)?;
                site.content_version = Some(infinity_storage::dao::exploration::bind_content(db, site.id,
                    site.content_version.as_deref().ok_or_else(|| invalid("missing content binding"))?).await.map_err(db_err)?);
            }
            state().sites.entry(site.id).or_insert(site);
        }
    }
    let sites = state().sites.values().filter(|site| site.system == system).cloned().collect::<Vec<_>>();
    super::super::upgrades::restore_sites(db, &sites.iter().map(|site| site.id).collect::<Vec<_>>()).await?;
    let mut prepared = Prepared { regions: Vec::new(), balls: Vec::new() };
    for mut site in sites {
        if site.dungeon_id.is_none() { continue; }
        if !super::instances::active(&site) { continue; }
        let definition = definition(&site)?;
        if site.in_space && !site.run.instantiated {
            let (scenery, gates) = objects::scenery(&site, &definition)?;
            site.run.scenery = Arc::new(scenery);
            site.run.gates = gates;
            site.run.instantiated = true;
            if let Some(current) = state().sites.get_mut(&site.id) { current.run = site.run.clone(); }
        }
        hacking::restore(db, &site).await?;
        prepared.regions.push((site.id, bounds(&site, &definition)));
        prepared.balls.extend(site.run.scenery.iter().cloned().map(|ball| (site.id, ball)));
        if definition.completion != model::Completion::Resources {
            if let Some(containers) = &site.containers {
                for row in infinity_storage::dao::exploration::containers(db, containers).await.map_err(db_err)? {
                    let ty = sde.types.get(row.type_id).ok_or_else(|| invalid(format!("stored container {} type {}", row.item_id, row.type_id)))?;
                    let security = if site.hacked.contains(&row.item_id) { 2 } else { 0 };
                    let mut ball = site_ball(row.item_id, row.type_id, row.pos, ty.radius.unwrap_or(300.0) as f32, Some(security));
                    if definition.rooms.iter().flat_map(|room| &room.objects).any(|object| object.name.is_some()) {
                        if let Some(object_id) = objects::container_object(&site, &definition, row.item_id)? {
                            if let Some(name) = definition.rooms.iter().flat_map(|room| &room.objects)
                                .find(|object| object.id == object_id).and_then(|object| object.name.as_ref()) {
                                ball.slim.push(("name", Value::unicode(name)));
                            }
                        }
                    }
                    prepared.balls.push((site.id, ball));
                }
            }
        }
    }
    Ok(prepared)
}

/// Complete original sleeping group identity, captured without moving its payload.
pub(crate) struct SleepingWave {
    pub site_id: i64,
    pub members: Vec<(i64, i32)>,
}

fn sleeping_owns(site: i64, members: &[(i64, i32)], sleeping: &[SleepingWave]) -> Result<bool, CallError> {
    let mut matched = false;
    for group in sleeping {
        if !group.members.iter().any(|(id, _)| members.iter().any(|(expected, _)| id == expected)) { continue; }
        if matched || group.site_id != site || group.members.len() != members.len()
            || !members.iter().all(|member| group.members.contains(member)) {
            return Err(invalid("persistent activity wave conflicts with sleeping NPC authority"));
        }
        matched = true;
    }
    Ok(matched)
}

struct WaveInstall {
    site_id: i64,
    key: String,
    members: Vec<crate::services::combat::npc::PreparedCold>,
    ids: Vec<i64>,
}

pub(crate) struct Encounters {
    waves: Vec<WaveInstall>,
    rosters: Vec<(i64, Vec<i64>)>,
    db: Db,
    world: std::sync::Weak<World>,
}

/// Resolve only already-started persistent encounters under the loader's existing
/// law fence. No activation SQL, encounter advancement or reward runs here.
pub(crate) async fn prepare_npcs(db: &Db, world: &World, weak: std::sync::Weak<World>,
    system: i64, law: &crate::services::crimewatch::law::LawCold,
    sleeping: &[SleepingWave]) -> Result<Encounters, CallError> {
    let sites: Vec<_> = state().sites.values().filter(|site| site.system == system
        && site.run.instance.is_some() && super::instances::active(site)).cloned().collect();
    let mut prepared = Encounters { waves: Vec::new(), rosters: Vec::new(), db: db.clone(), world: weak.clone() };
    for site in sites {
        let definition = definition(&site)?;
        let mut roster = Vec::new();
        for wave in definition.waves.iter().filter(|wave| site.run.started.contains(&wave.key)
            && !site.run.cleared.contains(&wave.key)) {
            let live: Vec<_> = site.run.members.iter().filter(|member| member.wave_key == wave.key
                && !member.dead && !site.run.killed.contains(&member.npc_id)).collect();
            if live.is_empty() { return Err(invalid("unfinished persistent wave has no surviving members")); }
            let identities: Vec<_> = live.iter().map(|member| (member.npc_id, member.type_id)).collect();
            roster.extend(live.iter().map(|member| member.npc_id));
            if sleeping_owns(site.id, &identities, sleeping)? { continue; }
            let mut members = Vec::with_capacity(live.len());
            for member in live {
                members.push(crate::services::combat::npc::prepare_cold(db, world, weak.clone(), law,
                    system, definition.npc_corporation, member).await?);
            }
            prepared.waves.push(WaveInstall { site_id: site.id, key: wave.key.clone(), members,
                ids: identities.into_iter().map(|identity| identity.0).collect() });
        }
        prepared.rosters.push((site.id, roster));
    }
    Ok(prepared)
}

impl Encounters {
    /// Called while the original sleeping payload is still borrowed, never
    /// consumed. Failure discards only the unpublished constructing System.
    pub(crate) fn install(self, actor: &mut crate::space::System) -> Result<Vec<(i64, Vec<i64>)>, CallError> {
        for wave in self.waves {
            for member in wave.members { member.install(actor)?; }
            super::waves::attach_group(actor, self.db.clone(), self.world.clone(), wave.site_id, wave.key, wave.ids);
        }
        Ok(self.rosters)
    }
}

pub(crate) fn publish_rosters(rosters: Vec<(i64, Vec<i64>)>) {
    let mut state = state();
    for (id, members) in rosters {
        if let Some(site) = state.sites.get_mut(&id) { site.npcs = Some(members); }
    }
}

#[cfg(all(test, feature = "tests-content"))]
mod tests;
