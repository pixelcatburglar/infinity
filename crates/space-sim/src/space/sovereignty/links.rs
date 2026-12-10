//! Actor-owned keyed Entosis targets and paid links.
//! Persisted Hubs and command nodes share replay, checkpoints and source
//! invalidation. Nodes retain the source Hub epoch and ADM, not the host system
//! defense multiplier. Live links and offline scoring are never restored.
mod score;
mod replay;
mod worker;

use std::{collections::{BTreeMap, HashMap}, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use {infinity_storage::dao::sovereignty::{capture::CaptureRow, sources::SourceChange}, crate::{services::sovereignty::{CaptureContributor, CaptureObservation}, space::{System, combat::{CombatPhase, valid_condition}, dist}}};
use infinity_core::time::filetime_from_unix_ms;

#[derive(Clone)]
pub(crate) struct LinkCycle {
    pub target_item_id: i64,
    pub target_epoch: i64,
    pub contributor: CaptureContributor,
    pub membership_generation: u64,
    pub activation: Arc<AtomicBool>,
    pub range_m: f64,
    pub scoring: bool,
    pub expires_sim: i64,
    /// True only between paid registration and the real fitted-active publication.
    pub publication_pending: bool,
}

#[derive(Clone)]
struct Segment { contributor: CaptureContributor, start: i64, end: i64 }

struct Inflight { token: u64, target_item_id: i64, epoch: i64, revision: i64, system_revision: i64, through: i64 }

#[derive(Default)]
pub(super) struct TargetState {
    anchor: Option<CaptureRow>,
    current: Option<CaptureRow>,
    active: HashMap<i64, LinkCycle>,
    segments: Vec<Segment>,
    watermarks: HashMap<i64, i64>,
    dirty: bool,
    frozen: Option<CaptureObservation>,
    inflight: Option<Inflight>,
    source_revision: i64,
    opened_at: i64,
    adm: Option<f64>,
    deadline_ms: i64,
    pressure: bool,
    endpoint_refused: bool,
}

#[derive(Default)]
pub(super) struct State {
    targets: BTreeMap<i64, TargetState>,
    next_token: u64,
}

/// Inspect capture runtime without retiring links or changing checkpoints.
pub(in crate::space) fn unload_blocked(system: &System) -> Option<&'static str> {
    if system.sovereignty.links.targets.is_empty() { None } else { Some("sovereignty_capture") }
}

fn ready(system: &System) -> bool {
    system.sovereignty.readiness.as_ref().is_some_and(|ready| ready.load(Ordering::Acquire))
}

/// The current defender endpoint closes overtime; cached windows never change
/// when live capital, prime or development values change.
pub(crate) fn window_allows(system: &System, alliance: i64) -> bool {
    let Some(defender) = system.sovereignty.alliance else { return true };
    if alliance == defender { return true; }
    let now = filetime_from_unix_ms(system.now_ms());
    let state = system.sovereignty.hub.and_then(|id| system.sovereignty.links.targets.get(&id));
    let incomplete = state.and_then(|state| state.current.as_ref()).is_some_and(|row| row.controlling_team != Some(defender) || row.score < 1.0);
    let epoch = system.sovereignty.version.map(|(epoch, _)| epoch);
    system.sovereignty.windows.iter().any(|window| Some(window.ownership_epoch) == epoch
        && window.state != 2 && window.starts_at <= now && (now < window.ends_at || incomplete))
}

pub(super) fn refresh_windows(system: &mut System) {
    let Some(target) = system.sovereignty.hub else { return };
    let Some(row) = system.sovereignty.links.targets.get(&target).and_then(|state| state.current.as_ref()) else { return };
    if system.sovereignty.alliance.is_none() || system.sovereignty.campaigns.iter().any(|campaign| campaign.source_item_id == target && matches!(campaign.state, 0 | 1)) { return; }
    let complete = row.controlling_team == Some(row.defender_team) && row.score >= 1.0;
    let epoch = row.ownership_epoch;
    let at = row.score_sim_time;
    let windows = &mut system.sovereignty.windows;
    let mut changed = false;
    if complete {
        system.sovereignty.links.targets.get_mut(&target).expect("installed Hub target").endpoint_refused = false;
        for window in windows.iter_mut().filter(|window| window.ownership_epoch == epoch && window.state == 1) {
            window.state = 0;
            changed = true;
        }
    } else if !windows.iter().any(|window| window.ownership_epoch == epoch && window.state == 1) {
        if let Some(window) = windows.iter_mut().filter(|window| window.ownership_epoch == epoch && window.state == 0 && window.starts_at <= at).max_by_key(|window| window.day) {
            window.state = 1;
            changed = true;
        }
    }
    if changed { super::window_changed(system); }
}

/// Snapshot actor membership and the window-admitted target before source proof admission.
pub(crate) fn admission(system: &System, character: i64, ship: i64, target: i64) -> Option<(i64, u64)> {
    let state = system.sovereignty.links.targets.get(&target)?;
    let row = state.current.as_ref()?;
    if !ready(system) || state.frozen.is_some() || state.pressure
        || system.sovereignty.campaigns.iter().any(|campaign| campaign.source_item_id == target && matches!(campaign.state, 0 | 1))
        || (state.adm.is_none() && !window_allows(system, system.pilot_ball(character).map_or(0, |ball| ball.alliance_id)))
        || row.target_item_id != target || !system.visible_to(character, target)
        || !system.pilot_ball(character).is_some_and(|ball| ball.id == ship) {
        return None;
    }
    let record = system.actor_combat.get(&ship)?;
    if !matches!(record.phase, CombatPhase::Live) || !record.health.single().is_some_and(valid_condition) { return None; }
    Some((row.ownership_epoch, record.membership_generation))
}

/// Reuse the original source proof only for the same module activation.
pub(crate) fn cycle(system: &System, module: i64, activation: &Arc<AtomicBool>) -> Option<LinkCycle> {
    system.sovereignty.links.targets.values().find_map(|state| state.active.get(&module)
        .filter(|link| Arc::ptr_eq(&link.activation, activation)).cloned())
}

/// Check a prospective paid cycle without changing actor state.
pub(crate) fn valid_paid(system: &System, cycle: &LinkCycle) -> bool {
    system.sovereignty.links.targets.get(&cycle.target_item_id)
        .is_some_and(|state| !state.pressure && state.frozen.is_none()) && valid(system, cycle)
}

fn valid(system: &System, cycle: &LinkCycle) -> bool {
    let source = &cycle.contributor;
    let Some(state) = system.sovereignty.links.targets.get(&cycle.target_item_id) else { return false };
    let Some(row) = state.current.as_ref() else { return false };
    if !ready(system) || system.sovereignty.campaigns.iter().any(|campaign| campaign.source_item_id == cycle.target_item_id && matches!(campaign.state, 0 | 1))
        || (state.adm.is_none() && !window_allows(system, source.alliance_id))
        || row.target_item_id != cycle.target_item_id || row.ownership_epoch != cycle.target_epoch
        || !cycle.range_m.is_finite() || cycle.range_m < 0.0
        || state.watermarks.get(&source.character_id).is_some_and(|&revision| revision > source.source_revision)
        || !system.pilot_ball(source.character_id).is_some_and(|ball| ball.id == source.ship_id)
        || !system.visible_to(source.character_id, cycle.target_item_id)
        || !crate::services::combat::targeting_charges::has_target(source.character_id, cycle.target_item_id) { return false; }
    let Some(record) = system.actor_combat.get(&source.ship_id) else { return false };
    if !matches!(record.phase, CombatPhase::Live) || record.membership_generation != cycle.membership_generation
        || !record.health.single().is_some_and(valid_condition) { return false; }
    if !crate::services::effects::lifecycle::activation_current(
        source.module_id, source.character_id, &cycle.activation,
    ) || (cycle.publication_pending && cycle.activation.load(Ordering::Relaxed)) {
        return false;
    }
    let Some((online, active)) = record.fit.dogma.module_state(source.module_id) else { return false };
    if !online || (!active && !cycle.publication_pending) { return false; }
    let (Some(ship), Some(target)) = (system.ball(source.ship_id), system.ball(cycle.target_item_id)) else { return false };
    if ship.mode == crate::space::MODE_WARP || target.mode == crate::space::MODE_WARP { return false; }
    let distance = dist(ship.position_at(system.now_ms()), target.position_at(system.now_ms()));
    let radii = f64::from(ship.radius) + f64::from(target.radius);
    distance.is_finite() && radii.is_finite() && radii >= 0.0 && (distance - radii).max(0.0) <= cycle.range_m
}

fn truncate(state: &mut TargetState, module: i64, at: i64) {
    for segment in state.segments.iter_mut().rev().filter(|segment| segment.contributor.module_id == module && segment.end > at) {
        segment.end = at.max(segment.start);
    }
}

fn force(system: &mut System, cycle: &LinkCycle) {
    if crate::services::effects::lifecycle::force_inactive(cycle.contributor.module_id, &cycle.activation) {
        system.fitted_module_active(cycle.contributor.ship_id, cycle.contributor.module_id, false);
        system.refresh_projection_target(cycle.contributor.ship_id);
    }
}

/// Called only after the module's resource payment has succeeded.
pub(crate) fn paid_cycle(system: &mut System, cycle: LinkCycle) -> bool {
    let target = cycle.target_item_id;
    if !ready(system) || system.sovereignty.links.targets.get(&target).is_none_or(|state| state.frozen.is_some()) { return false; }
    let now = filetime_from_unix_ms(system.now_ms());
    if !valid(system, &cycle) {
        force(system, &cycle);
        stop(system, cycle.contributor.module_id, &cycle.activation);
        return false;
    }
    let state = &system.sovereignty.links.targets[&target];
    if cycle.expires_sim <= now || state.pressure { return false; }
    let module = cycle.contributor.module_id;
    if system.sovereignty.links.targets.values().any(|state| state.active.get(&module).is_some_and(|old| old.target_item_id != target || !Arc::ptr_eq(&old.activation, &cycle.activation))) { return false; }
    if cycle.scoring && state.segments.len() >= infinity_config::game().space.sovereignty_max_pending_segments {
        replay::boundary(system, target, now);
        let state = system.sovereignty.links.targets.get_mut(&target).expect("installed target");
        for segment in &mut state.segments {
            if segment.end > now { segment.end = now.max(segment.start); }
        }
        state.pressure = true;
        replay::boundary(system, target, now);
        return false;
    }
    let state = system.sovereignty.links.targets.get_mut(&target).expect("installed target");
    let watermark = state.watermarks.entry(cycle.contributor.character_id).or_insert(cycle.contributor.source_revision);
    *watermark = (*watermark).max(cycle.contributor.source_revision);
    replay::boundary(system, target, now);
    let state = system.sovereignty.links.targets.get_mut(&target).expect("installed target");
    truncate(state, module, now);
    if cycle.scoring {
        state.segments.push(Segment { contributor: cycle.contributor.clone(), start: now, end: cycle.expires_sim });
    }
    let ship = cycle.contributor.ship_id;
    let inserted = state.active.insert(module, cycle).is_none();
    if inserted { system.refresh_projection_target(ship); }
    replay::boundary(system, target, now);
    true
}

/// Clear a first-cycle link's pending admission once the real active bit publishes.
pub(crate) fn publish_start(system: &mut System, module: i64, activation: &Arc<AtomicBool>) -> bool {
    let Some(link) = cycle(system, module, activation) else { return false };
    if !link.publication_pending || link.expires_sim <= filetime_from_unix_ms(system.now_ms()) || !valid_paid(system, &link) { return false; }
    let Some(record) = system.actor_combat.get(&link.contributor.ship_id) else { return false };
    if record.fit.dogma.module_state(module) != Some((true, true)) { return false; }
    let Some(link) = system.sovereignty.links.targets.get_mut(&link.target_item_id).and_then(|state| state.active.get_mut(&module))
        .filter(|link| Arc::ptr_eq(&link.activation, activation)) else { return false };
    link.publication_pending = false;
    true
}

/// Explicit lifecycle retirement; a request flag alone does not retire the link.
pub(crate) fn stop(system: &mut System, module: i64, activation: &Arc<AtomicBool>) {
    let Some(link) = cycle(system, module, activation) else { return };
    let target = link.target_item_id;
    let now = filetime_from_unix_ms(system.now_ms());
    replay::boundary(system, target, now);
    let state = system.sovereignty.links.targets.get_mut(&target).expect("installed target");
    truncate(state, module, now);
    let ship = state.active.remove(&module).expect("matching active link").contributor.ship_id;
    system.refresh_projection_target(ship);
    replay::boundary(system, target, now);
}

pub(crate) fn blocks(system: &System, ship: i64) -> bool {
    system.sovereignty.links.targets.values().any(|state| state.active.values().any(|link| link.contributor.ship_id == ship))
}

/// Capital-sized ships cannot receive assistance while an Entosis link is active.
pub(crate) fn assistance_blocked(system: &System, ship: i64) -> bool {
    blocks(system, ship) && system.actor_combat.get(&ship).is_some_and(|record| {
        let capital = record.fit.dogma.value(infinity_dogma::Key::Ship, infinity_core::consts::dogma::ATTR_IS_CAPITAL_SIZE);
        capital.is_finite() && capital > 0.0
    })
}

pub(super) fn install(system: &mut System, target: Option<CaptureRow>) {
    if let Some(target) = target {
        let revision = system.sovereignty.version.map_or(0, |(_, revision)| revision);
        install_target(system, target, revision, None);
    }
}

pub(super) fn install_target(system: &mut System, target: CaptureRow, source_revision: i64, adm: Option<f64>) {
    let id = target.target_item_id;
    retire_target(system, id);
    system.sovereignty.links.targets.insert(id, TargetState {
        opened_at: target.score_sim_time, anchor: Some(target.clone()), current: Some(target), source_revision, adm, ..Default::default()
    });
    let now = filetime_from_unix_ms(system.now_ms());
    replay::boundary(system, id, now);
}

pub(super) fn rebind(system: &mut System, target: i64, revision: i64) {
    let Some(state) = system.sovereignty.links.targets.get_mut(&target) else { return };
    if state.source_revision == revision { return; }
    state.source_revision = revision;
    state.inflight = None;
    state.dirty = true;
    if let Some(observation) = &mut state.frozen { observation.system_revision = revision; }
}

pub(super) fn retire_target(system: &mut System, target: i64) {
    if let Some(old) = system.sovereignty.links.targets.remove(&target) {
        for cycle in old.active.values() {
            force(system, cycle);
            system.refresh_projection_target(cycle.contributor.ship_id);
        }
    }
}

pub(in crate::space) fn removed(system: &mut System, item: i64) {
    if system.sovereignty.links.targets.contains_key(&item) {
        retire_target(system, item);
        return;
    }
    loop {
        let Some(cycle) = system.sovereignty.links.targets.values().flat_map(|state| state.active.values())
            .find(|link| link.contributor.ship_id == item || link.contributor.module_id == item).cloned() else { break };
        force(system, &cycle);
        stop(system, cycle.contributor.module_id, &cycle.activation);
    }
    if let Some(character) = system.ball(item).and_then(|ball| ball.char_id) {
        for state in system.sovereignty.links.targets.values_mut() {
            if !state.active.values().any(|link| link.contributor.character_id == character)
                && !state.segments.iter().any(|segment| segment.contributor.character_id == character) {
                state.watermarks.remove(&character);
            }
        }
    }
}

pub(super) fn invalidate(system: &mut System, changes: &[SourceChange]) {
    for state in system.sovereignty.links.targets.values_mut() {
        for change in changes {
            if state.active.values().any(|link| link.contributor.character_id == change.character_id)
                || state.segments.iter().any(|segment| segment.contributor.character_id == change.character_id) {
                let watermark = state.watermarks.entry(change.character_id).or_insert(change.revision);
                *watermark = (*watermark).max(change.revision);
            }
        }
    }
    replay::invalidate(system, changes);
    loop {
        let Some(cycle) = system.sovereignty.links.targets.values().flat_map(|state| state.active.values())
            .find(|link| changes.iter().any(|change| change.character_id == link.contributor.character_id && change.revision > link.contributor.source_revision)).cloned() else { break };
        force(system, &cycle);
        stop(system, cycle.contributor.module_id, &cycle.activation);
    }
}

pub(super) fn close(system: &mut System) {
    worker::close(system);
    let targets: Vec<_> = system.sovereignty.links.targets.keys().copied().collect();
    for target in targets { retire_target(system, target); }
}

pub(in crate::space) fn tick(system: &mut System) {
    if system.sovereignty.links.targets.is_empty() { return; }
    loop {
        let Some(cycle) = system.sovereignty.links.targets.values().flat_map(|state| state.active.values()).find(|link| !valid(system, link)).cloned() else { break };
        force(system, &cycle);
        stop(system, cycle.contributor.module_id, &cycle.activation);
    }
    worker::tick(system);
}

#[cfg(all(test, feature = "tests-space"))] mod tests;
