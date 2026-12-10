//! Transient, independent faction-police pursuit, never a criminal flag or CONCORD response.
//! Mirrors crimewatchSvc security thresholds and standingsvc skill-adjusted standings.
//! Entry loads facts once; committed standing/security notices carry their new
//! scalars into the actor. No tables, recurring queries or restart recovery.
//! Police use ordinary SDE NPC weapons, locks and projections; they cannot follow warps.
mod rules;
use std::{collections::HashMap, sync::Arc};
use crate::space::{System, World, MODE_WARP};
use infinity_core::{messages, time::{now_ms, seconds_to_ms}};
use infinity_service::call::CallError;
use marshal::Value;

#[derive(Default)]
pub(crate) struct State {
    entries: HashMap<i64, Watch>,
    /// Reverse index only; the Watch owns each pursuit and its officer list.
    officers: HashMap<i64, i64>,
}
struct Watch {
    ship: i64,
    generation: u64,
    request: u64,
    security: Option<f64>,
    standing: Option<f64>,
    wanted: bool,
    visible: bool,
    ticket: Option<u64>,
    spawning: bool,
    npcs: Vec<i64>,
}
fn visible(s: &System, ship: i64) -> bool {
    s.ball(ship).is_some_and(|ball| ball.cloak == 0 && ball.mode != MODE_WARP)
        && !s.npc_target_ignored(ship)
}
fn current(s: &System, character: i64, ship: i64, generation: u64) -> bool {
    s.pilot_ball(character).is_some_and(|ball| ball.id == ship)
        && s.combat_membership_generation(ship) == Some(generation)
}

/// Shared piloted-ship admission root, including restored logins and transfers.
pub(crate) fn entered(s: &mut System, ship: i64) {
    let Some(character) = s.ball(ship).and_then(|ball| ball.char_id) else { return };
    if s.sde().and_then(|sde| s.ball(ship).and_then(|ball| sde.types.get(ball.type_id)))
        .is_some_and(|kind| kind.group_id == Some(infinity_core::consts::GROUP_CAPSULE)) { return; }
    let Some((faction, _)) = s.sde().and_then(|sde| rules::empire(sde, s.system_id())) else { return };
    let Some(generation) = s.combat_membership_generation(ship) else { return };
    let Some(world) = s.combat_world() else { return };
    if s.police.entries.get(&character).is_some_and(|entry| entry.ship != ship || entry.generation != generation) {
        let old = ship_for(s, character);
        departed(s, old);
    }
    let request = crate::space::targeting::next_generation();
    let entry = s.police.entries.entry(character).or_insert(Watch {
        ship, generation, request, security: None, standing: None,
        wanted: false, visible: false, ticket: None, spawning: false, npcs: Vec::new(),
    });
    entry.request = request;
    let system = s.system_id();
    s.defer(async move {
        let result = async {
            let status = super::security_status(world.db(), character).await?;
            let raw = infinity_service::standings::standing(world.db(), character, faction).await?;
            Ok::<_, CallError>((status, raw))
        }.await;
        match result {
            Ok((status, raw)) => { world.with(system, move |s| {
                if !current(s, character, ship, generation)
                    || s.police.entries.get(&character).is_none_or(|entry| entry.request != request) { return; }
                let entry = s.police.entries.get_mut(&character).unwrap();
                // A post-commit notice that raced this cold read is newer.
                entry.security.get_or_insert(status);
                entry.standing.get_or_insert(raw);
                evaluate(s, character, true);
            }).await; }
            Err(error) => tracing::warn!(character, ?error, "faction police admission failed"),
        }
    });
}
fn ship_for(s: &System, character: i64) -> i64 { s.police.entries.get(&character).map_or(0, |entry| entry.ship) }

/// Every standing writer and security writer queues these notices after COMMIT,
/// including mission declines, script changes and GM commands. The payload is
/// authoritative: even periodic positive bounty notices cause zero DB reads.
pub(crate) fn changed(world: &World, character: i64, event: &str, args: &[Value]) {
    let change = match event {
        "OnSecurityStatusUpdate" => args.first().and_then(Value::as_float).map(|value| (None, value)),
        "OnStandingSet" if args.get(1).and_then(Value::as_int) == Some(character) =>
            args.first().and_then(Value::as_int).zip(args.get(2).and_then(Value::as_float)).map(|(faction, value)| (Some(faction), value)),
        _ => None,
    };
    let Some((faction, value)) = change else { return };
    let Some(session) = world.online_session(character).filter(|session| session.station_id.is_none()) else { return };
    if let (Some(system), Some(ship)) = (session.system_id, session.ship_id) {
        world.post(system, move |s| {
            if faction.is_some_and(|faction| s.sde().and_then(|sde| rules::empire(sde, system)).is_none_or(|(owner, _)| owner != faction)) { return; }
            let Some(entry) = s.police.entries.get_mut(&character).filter(|entry| entry.ship == ship) else { return };
            let previous = if faction.is_some() { entry.standing } else { entry.security };
            let declined = previous.is_some_and(|previous| value < previous);
            if faction.is_some() { entry.standing = Some(value); } else { entry.security = Some(value); }
            evaluate(s, character, declined);
        });
    }
}
fn evaluate(s: &mut System, character: i64, allow_start: bool) {
    let Some(entry) = s.police.entries.get(&character) else { return };
    let (ship, Some(status), Some(raw)) = (entry.ship, entry.security, entry.standing) else { return };
    if !current(s, character, ship, entry.generation) { return; }
    let Some((faction, security)) = s.sde().and_then(|sde| rules::empire(sde, s.system_id())) else { return };
    let group = s.sde().and_then(|sde| s.ball(ship).and_then(|ball| sde.types.get(ball.type_id))).and_then(|kind| kind.group_id);
    let standing = s.with_combat_fit(ship, |fit, _, _|
        infinity_social::standings::bonuses::effective_faction(&fit.dogma, raw, faction));
    let wanted = standing.is_some_and(|standing| rules::wanted(security, status, standing, group));
    s.police.entries.get_mut(&character).unwrap().wanted = wanted;
    if !wanted { cancel(s, character); }
    else { visibility(s, ship); if allow_start { start(s, character); } }
}

/// Called when the shared scene location changes, so arrival uncloak is a real
/// discrete start and a warp/cloak immediately retires any inbound deployment.
pub(crate) fn visibility(s: &mut System, ship: i64) {
    let Some(character) = s.ball(ship).and_then(|ball| ball.char_id) else { return };
    let visible = visible(s, ship);
    let Some(entry) = s.police.entries.get_mut(&character).filter(|entry| entry.ship == ship) else { return };
    let changed = entry.visible != visible;
    entry.visible = visible;
    if !visible { cancel(s, character); }
    else if changed { start(s, character); }
}
fn start(s: &mut System, character: i64) {
    let Some(entry) = s.police.entries.get(&character) else { return };
    if !entry.wanted || !entry.visible || entry.ticket.is_some() { return; }
    let (ship, generation) = (entry.ship, entry.generation);
    if !current(s, character, ship, generation) { return; }
    let ticket = crate::space::targeting::next_generation();
    s.police.entries.get_mut(&character).unwrap().ticket = Some(ticket);
    s.notify_pilot(character, "OnRemoteMessage", vec![Value::str(messages::MSG_CUSTOM_NOTIFY),
        Value::dict([("notify", Value::unicode(messages::police::INBOUND))])]);
    let deadline = s.now_ms().saturating_add(seconds_to_ms(infinity_config::game().crimewatch.police_delay_secs as f64) as i64);
    s.schedule_at(deadline, move |s| {
        if !pursuing(s, character, ticket) { return; }
        let Some(world) = s.combat_world() else { return };
        s.police.entries.get_mut(&character).unwrap().spawning = true;
        let system = s.system_id();
        s.defer(async move {
            if let Err(error) = deploy(&world, system, character, ticket).await {
                tracing::warn!(character, ?error, "faction police deployment failed");
                world.with(system, move |s| { if pursuing(s, character, ticket) { cancel(s, character); } }).await;
            }
        });
    });
}
fn pursuing(s: &System, character: i64, ticket: u64) -> bool {
    s.police.entries.get(&character).is_some_and(|entry| entry.ticket == Some(ticket)
        && current(s, character, entry.ship, entry.generation) && visible(s, entry.ship))
}
async fn deploy(world: &Arc<World>, system: i64, character: i64, ticket: u64) -> Result<(), CallError> {
    let Some((faction, _)) = rules::empire(world.sde(), system) else { return Ok(()) };
    let (corporation, hulls) = rules::fleet(world.sde(), faction)
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("faction police fleet has no valid combat hull")))?;
    for kind in hulls.into_iter().take(infinity_config::game().crimewatch.police_fleet_size as usize) {
        let position = world.with(system, move |s| {
            pursuing(s, character, ticket).then(|| s.pilot_ball(character).and_then(|ball| s.sample_position(ball.id))).flatten()
        }).await.flatten();
        let Some(mut position) = position else { return Ok(()) };
        position[0] += infinity_config::game().crimewatch.police_spawn_range;
        // Passive until registered in the same actor turn that restricts this
        // brain to the captured ship incarnation, never an innocent bystander.
        let id = crate::services::combat::npc::spawn(world.db(), world, system, kind, corporation, position, now_ms(), None).await?;
        world.with(system, move |s| {
            if pursuing(s, character, ticket) {
                s.police.entries.get_mut(&character).unwrap().npcs.push(id);
                s.police.officers.insert(id, character);
                s.set_police_npc_owner(id, character);
            } else { s.remove_ball(id); }
        }).await;
    }
    world.with(system, move |s| {
        if pursuing(s, character, ticket) { s.police.entries.get_mut(&character).unwrap().spawning = false; }
    }).await;
    Ok(())
}
fn cancel(s: &mut System, character: i64) {
    let Some(entry) = s.police.entries.get_mut(&character) else { return };
    entry.ticket = None;
    entry.spawning = false;
    let ids = std::mem::take(&mut entry.npcs);
    for id in ids { s.police.officers.remove(&id); s.remove_ball(id); }
}
/// Shared scene-exit root covers docking, transfer, boarding, death and logout.
pub(crate) fn departed(s: &mut System, ship: i64) {
    let character = s.police.entries.iter().find(|(_, entry)| entry.ship == ship).map(|(&character, _)| character);
    if let Some(character) = character { cancel(s, character); s.police.entries.remove(&character); }
    if let Some(owner) = s.police.officers.remove(&ship) {
        let entry = s.police.entries.get_mut(&owner).unwrap();
        entry.npcs.retain(|id| *id != ship);
        if entry.npcs.is_empty() { entry.ticket = None; entry.spawning = false; }
    }
}
/// Police never switch to drones, aggressors or a replacement player hull.
pub(crate) fn target_allowed(s: &System, npc: i64, target: i64) -> bool {
    let Some(character) = s.police.officers.get(&npc).copied() else { return true };
    s.police.entries.get(&character).is_some_and(|entry|
        entry.ship == target && current(s, character, target, entry.generation) && visible(s, target))
}
/// Runs after an existing brain decision, not a new polling task. Once the
/// last officer loses its target, retire the whole pursuit without rearming.
pub(crate) fn npc_thought(s: &mut System, npc: i64) {
    let Some(owner) = s.police.officers.get(&npc).copied() else { return };
    if s.police.entries.get(&owner).is_some_and(|entry| !entry.spawning
        && entry.npcs.iter().all(|id| !s.npc_has_target(*id))) { cancel(s, owner); }
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
