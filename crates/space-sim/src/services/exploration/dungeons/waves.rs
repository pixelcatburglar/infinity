//! Encounter activation and completion through real actor spawn groups. The
//! retained policy names room, prerequisite and chance; no periodic database
//! polling watches kills. Both clear-trigger labels follow the reference consumer's
//! prerequisite-group clearance rule, rather than inferring behavior from a label.
use super::*;
use crate::space::system::npc_sleep::NpcSpawnOrigin;
use std::{future::Future, pin::Pin};

type Work<'a> = Pin<Box<dyn Future<Output = Result<(), CallError>> + Send + 'a>>;

fn eligible(site: &Site, wave: &model::Wave) -> bool {
    if !site.run.active_rooms.contains(&wave.room) || site.run.started.contains(&wave.key) { return false; }
    let prerequisite = wave.prerequisites.iter().all(|key| site.run.cleared.contains(key));
    match wave.trigger {
        model::Trigger::Room => prerequisite,
        model::Trigger::Cleared | model::Trigger::BattleshipsDestroyed => prerequisite,
        model::Trigger::ContainerHacked => !site.hacked.is_empty() && prerequisite,
        model::Trigger::Countdown => prerequisite && site.run.countdowns.get(&wave.key) == Some(&true),
    }
}

pub(super) fn advance<'a>(db: &'a Db, world: &'a Arc<World>, site_id: i64) -> Work<'a> {
    Box::pin(async move {
        loop {
            let (system, origin, definition) = {
                let state = state();
                let Some(site) = state.sites.get(&site_id) else { return Ok(()) };
                (site.system, site.pos, definition(site)?)
            };
            let next = {
                let mut state = state();
                let Some(site) = state.sites.get_mut(&site_id) else { return Ok(()) };
                for wave in definition.waves.iter().filter(|wave| wave.trigger == model::Trigger::Countdown
                    && site.run.active_rooms.contains(&wave.room) && !site.run.started.contains(&wave.key)) {
                    if site.run.countdowns.contains_key(&wave.key) { continue; }
                    site.run.countdowns.insert(wave.key.clone(), false);
                    let key = wave.key.clone();
                    let weak = Arc::downgrade(world);
                    let db = db.clone();
                    let system = site.system;
                    world.schedule(system, seconds_to_ms(wave.delay_seconds as f64), move |actor| actor.defer(async move {
                        let Some(world) = weak.upgrade() else { return };
                        if let Some(site) = super::state().sites.get_mut(&site_id) { site.run.countdowns.insert(key, true); }
                        if let Err(error) = advance(&db, &world, site_id).await {
                            warn!(target: "infinity_server::services::exploration", site_id, "delayed wave: {}", err_text(error));
                        }
                    }));
                }
                let next = definition.waves.iter().position(|wave| eligible(site, wave));
                if let Some(index) = next { site.run.started.insert(definition.waves[index].key.clone()); }
                next
            };
            let Some(index) = next else { consider_completion(db, world, site_id, &definition); return Ok(()) };
            let wave = &definition.waves[index];
            if rand01() >= wave.chance {
                if let Some(site) = state().sites.get_mut(&site_id) { site.run.cleared.insert(wave.key.clone()); }
                continue;
            }
            let corporation = definition.npc_corporation;
            let mut members = Vec::with_capacity(wave.spawns.len());
            let centre = wave.placement.as_ref().map(|placement| placement.offset(site_id, &wave.key)).unwrap_or([0.0; 3]);
            let result = async {
                for spawn in &wave.spawns {
                    let choice = pick(&spawn.candidates).ok_or_else(|| invalid("empty published NPC selector"))?;
                    let ty = world.sde().types.get(choice.type_id).ok_or_else(|| invalid("published NPC type disappeared"))?;
                    let offset = std::array::from_fn(|axis| spawn.offset[axis] + centre[axis]);
                    let position = model::distribution::position(origin, offset, choice.distance.unwrap_or(spawn.distance),
                        spawn.vertical, choice.minimum_distance);
                    members.push(crate::services::combat::npc::spawn(db, world, system, ty, corporation, position,
                        infinity_core::time::now_ms(), Some(crate::space::HOSTILE_TO_ALL)).await?);
                }
                Ok::<(), CallError>(())
            }.await;
            if let Err(error) = result {
                for id in members { world.remove_ball(system, id).await; }
                if let Some(site) = state().sites.get_mut(&site_id) { site.run.started.remove(&wave.key); }
                return Err(error);
            }
            let active = {
                let mut state = state();
                if let Some(site) = state.sites.get_mut(&site_id) {
                    site.npcs.get_or_insert_with(Vec::new).extend(members.iter().copied());
                    true
                } else { false }
            };
            if !active {
                for id in members { world.remove_ball(system, id).await; }
                return Ok(());
            }
            let db = db.clone();
            let weak = Arc::downgrade(world);
            let key = wave.key.clone();
            world.with(system, move |actor| {
                let group = actor.spawn_group(members, move |actor| actor.defer(async move {
                    let Some(world) = weak.upgrade() else { return };
                    if let Some(site) = state().sites.get_mut(&site_id) { site.run.cleared.insert(key); }
                    if let Err(error) = advance(&db, &world, site_id).await {
                        warn!(target: "infinity_server::services::exploration", site_id, "wave advancement: {}", err_text(error));
                    }
                }));
                if actor.group_remaining(group) != 0 && !actor.mark_npc_group_sleepable(group, NpcSpawnOrigin::Exploration(site_id)) {
                    warn!(target: "infinity_server::services::exploration", site_id, group, "dungeon group refused NPC sleep marking");
                }
            }).await.ok_or_else(|| invalid("encounter actor disappeared"))?;
        }
    })
}
