use infinity_core::time::{filetime_now};
use super::*;
use crate::services::combat::NEXT_LOCK;
use crate::services::combat::groups_health::{Condition, ShipStats};
use crate::services::combat::tests::remote_repair_db;
use crate::services::effects::{projection::Projection, EffectKind, JammingType};
use crate::services::fit::attributes::tests::ship_fit;
use infinity_sde::testing::types::placement_fixture;
use crate::space::system::tests::events::{install_projection_sde, publish_scene_prefix};
use crate::space::{Pilots, System};
use infinity_core::consts::{GROUP_SUN, GROUP_WRECK, dogma::{ATTR_MAX_LOCKED_TARGETS, ATTR_MAX_TARGET_RANGE}};

/// Synthetic placement type carrying a group the fixture marks global.
const GLOBAL_TARGET_TYPE: i32 = 7;

type NotifyRx = tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>;

fn channel() -> (NotifyTx, NotifyRx) {
    tokio::sync::mpsc::unbounded_channel()
}
/// Remove only this case's global lock entries, including on panic.
struct LockGuard { character: i64, ship: i64 }

impl Drop for LockGuard {
    fn drop(&mut self) {
        let mut st = state();
        st.targets.remove(&self.character);
        st.locking.retain(|&(ch, _), _| ch != self.character);
        st.announced_locks.retain(|&(ch, _), _| ch != self.character);
        st.capacitor.remove(&self.ship);
    }
}

fn placed_ball(id: i64, owner: Option<i64>, radius: f32, x: f64) -> Ball {
    let mut ball = remote_repair_db::ball(id, 1, owner.unwrap_or(0));
    ball.char_id = owner;
    ball.radius = radius;
    ball.pos = [x, 0.0, 0.0];
    ball
}

/// Install a resident fit with the fitted max-target range, a positive ship
/// lock limit and a positive pilot lock limit. Existing cases keep one spare
/// slot above the one pending attempt; a later patch can lower either limit.
fn install_limits(system: &mut System, ship: i64, range: f64, ship_limit: f64, pilot_limit: f64) {
    let mut fit = ship_fit(&[(ATTR_MAX_TARGET_RANGE, range), (ATTR_MAX_LOCKED_TARGETS, ship_limit)]);
    fit.apply_character_inputs(&pilot_limit_inputs(pilot_limit));
    let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
    system.install_condition(ship, Condition { now: stats.max, stats, shield_at: filetime_now() }, fit);
}

struct LockScene {
    system: System,
    system_id: i64,
    sde: Arc<infinity_sde::Sde>,
    character: i64,
    ship: i64,
    target: i64,
    target_pilot: i64,
    owner: NotifyTx,
    owner_rx: NotifyRx,
    ui_rx: NotifyRx,
    target_rx: NotifyRx,
    attempt: u64,
    _guard: LockGuard,
}

/// A real system holding a stopped source and target with a pending lock
/// attempt; `range` is the installed resident fitted max-target range.
fn lock_scene(source_radius: f32, target_radius: f32, center: f64, range: f64, global: Option<(i32, i32)>) -> LockScene {
    crate::tests::init_config();
    let base = NEXT_LOCK.fetch_add(10, Ordering::Relaxed) as i64;
    let (ship, character, target, target_pilot) = (base, base + 1, base + 2, base + 3);
    let system_id = base + 4;
    let registry = Arc::new(Pilots::default());
    let (owner, owner_rx) = channel();
    let (target_tx, target_rx) = channel();
    registry.register_pilot(character, owner.clone());
    registry.register_pilot(target_pilot, target_tx);
    let mut system = System::new(system_id, registry, 1000);
    let groups: Vec<(i32, Option<i32>)> = global.into_iter().map(|(type_id, group)| (type_id, Some(group))).collect();
    let sde = placement_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT), &groups);
    install_projection_sde(&mut system, sde.clone());
    system.insert(placed_ball(ship, Some(character), source_radius, 0.0));
    let mut target_ball = placed_ball(target, Some(target_pilot), target_radius, center);
    if let Some((type_id, _)) = global { target_ball.type_id = type_id; target_ball.global = true; }
    system.insert(target_ball);
    install_limits(&mut system, ship, range, 2.0, 2.0);
    let (ui, ui_rx) = channel();
    let attempt = NEXT_LOCK.fetch_add(1, Ordering::Relaxed);
    let begun = state().begin_lock(ship, character, target, attempt, system.now_ms(), Some(ui));
    assert!(begun);
    assert!(state().commit_lock(character, target, attempt));
    LockScene { system, system_id, sde, character, ship, target, target_pilot, owner, owner_rx, ui_rx, target_rx,
        attempt, _guard: LockGuard { character, ship } }
}

/// Commit one real fitting patch that keeps the scene's positive ship lock
/// limit and replaces the resident range, then drain the queued actor actions
/// plus the owner's fit notification. The pilot limit stays on the character
/// domain, which a ship fitting patch does not replace.
fn republish_range(f: &mut LockScene, from: f64, to: f64) {
    publish_ship_limits(f, from, to, 2.0);
    assert_eq!(f.system.with_combat_fit(f.ship, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE)), Some(to));
}

fn ship_limit_fit(range: f64, ship_limit: f64) -> crate::services::fit::Fit {
    ship_fit(&[(ATTR_MAX_TARGET_RANGE, range), (ATTR_MAX_LOCKED_TARGETS, ship_limit)])
}

fn pilot_limit_inputs(pilot_limit: f64) -> crate::services::fit::character::CharacterInputs {
    crate::services::fit::character::CharacterInputs {
        at: 1,
        attributes: Some(vec![(ATTR_MAX_LOCKED_TARGETS, pilot_limit)]),
        ..Default::default()
    }
}

fn publish_ship_limits(f: &mut LockScene, from_range: f64, to_range: f64, ship_limit: f64) {
    let previous = f.system.with_combat_fit(f.ship, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_MAX_LOCKED_TARGETS)).expect("resident ship limit");
    let candidates = [(from_range != to_range, ATTR_MAX_TARGET_RANGE, from_range, to_range), (previous != ship_limit, ATTR_MAX_LOCKED_TARGETS, previous, ship_limit)];
    let expected = candidates.into_iter().filter(|row| row.0);
    let before = ship_limit_fit(from_range, previous);
    let patch = ship_limit_fit(to_range, ship_limit).into_committed_fitting(&before);
    let generation = f.system.persistent_generation(f.ship).unwrap();
    assert!(f.system.publish_fitting(f.ship, f.character, generation, patch, vec![]));
    publish_scene_prefix(&mut f.system, false);
    let count = expected.clone().count();
    if count == 0 {
        assert!(f.owner_rx.try_recv().is_err(), "unchanged fitting publishes nothing");
        return;
    }
    let (event, args) = f.owner_rx.try_recv().expect("one fitting publication");
    assert_eq!(event, "OnModuleAttributeChanges");
    let [Value::List(changes)] = args.as_slice() else { panic!("one change list") };
    assert_eq!(changes.len(), count, "one row per changed attribute");
    for (_, attribute, old, new) in expected {
        assert!(changes.iter().any(|change| {
            let Value::Tuple(row) = change else { return false };
            row.len() == 8 && row[0] == Value::str("OnModuleAttributeChange") && row[1] == Value::Int(f.character)
                && row[2] == Value::Int(f.ship) && row[3] == Value::Int(i64::from(attribute)) && row[4].as_int().is_some()
                && row[5].as_float() == Some(new) && row[6].as_float() == Some(old) && row[7] == Value::None
        }), "exact changed row");
    }
    assert!(f.owner_rx.try_recv().is_err(), "no extra fitting publication");
}

/// The real admission request: the owner's notify handle and this case's UI channel.
fn request(f: &LockScene, ui_owner: Option<NotifyTx>) -> super::LockRequest {
    super::LockRequest { character: f.character, ship: f.ship, system: f.system_id, target: f.target,
        silent: false, owner: None, ui_owner, notify: f.owner.clone() }
}

/// Run the production completion callback with the incarnation tokens this
/// helper captures, the same ones the real timer captured at admission.
fn complete(f: &mut LockScene) {
    let request = request(f, None);
    let source = f.system.capture_ball(f.ship).unwrap();
    let target = f.system.capture_ball(f.target).unwrap();
    super::complete(&mut f.system, request, f.attempt, source, target);
}

/// Turn the fixture's pending attempt into a completed lock, the precondition
/// the ongoing-loss cases need; `present` stands in for the admission path.
fn complete_state(f: &LockScene) {
    assert!(state().commit_lock(f.character, f.target, f.attempt));
    let result = state().complete_lock(f.ship, f.character, f.target, f.attempt, f.system.now_ms(), true);
    assert_eq!(result, (true, true));
    assert!(has_target(f.character, f.target));
}

fn expect_lock_refusal(f: &mut LockScene) {
    assert!(!has_target(f.character, f.target));
    assert_eq!(f.ui_rx.try_recv().unwrap(), crate::client::target_lock_failure(f.character, f.target, f.attempt));
    assert!(f.ui_rx.try_recv().is_err());
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
}

fn expect_add(f: &mut LockScene) {
    assert!(has_target(f.character, f.target));
    assert_eq!(f.owner_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("add"), Value::Int(f.target)]));
    assert_eq!(f.target_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("otheradd"), Value::Int(f.ship)]));
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
    assert!(f.ui_rx.try_recv().is_err());
}

/// Evaluate the real actor admission inside a scene built for the given
/// geometry and fitted range, not a copied distance formula.
fn admission(source_radius: f32, target_radius: f32, center: f64, range: f64) -> Result<(), CallError> {
    let mut f = lock_scene(source_radius, target_radius, center, range, None);
    admission_in_system(&mut f)
}

fn expect_range_refusal(result: Result<(), CallError>, gap: f64, range: f64) {
    let Err(CallError::User { msg, dict }) = result else { panic!("expected a lock range refusal") };
    assert_eq!(msg, messages::MSG_CUSTOM_NOTIFY);
    assert_eq!(dict, vec![("notify".into(), Value::unicode(messages::target_lock_range(metres_to_km(gap), metres_to_km(range))))]);
}

/// Run the real actor admission after removing the fixture's artificial
/// pending attempt; a registered attempt is written back so the completion
/// driver stays bound to the actual attempt.
fn admission_in_system(f: &mut LockScene) -> Result<(), CallError> {
    state().locking.remove(&(f.character, f.target));
    let (ui, ui_rx) = channel();
    f.ui_rx = ui_rx;
    let request = request(f, Some(ui));
    let LockAdmission::Complete(result) = add_in_system(&mut f.system, f.sde.as_ref(), request)
        else { panic!("fixture ship is not recloner protected") };
    if let Some(lock) = state().locking.get(&(f.character, f.target)) { f.attempt = lock.attempt; }
    result.map(|_| ())
}

/// Real admission; returns the pending attempt's absolute actor deadline from
/// the same lock-time inputs production used.
fn admit(f: &mut LockScene) -> i64 {
    assert!(admission_in_system(f).is_ok());
    let target = f.system.ball(f.target).unwrap();
    let signature = attr(f.sde.as_ref(), target.type_id, ATTR_SIGNATURE_RADIUS, f64::from(target.radius));
    let scan = f.system.with_combat_fit(f.ship, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_SCAN_RESOLUTION)).unwrap();
    f.system.now_ms() + i64::try_from(lock_time_ms(scan, signature)).unwrap_or(i64::MAX)
}

/// One fence-table row: admit a real pending attempt, apply the mutation,
/// advance to the deadline and expect only the original UI failure.
fn fenced(center: f64, range: f64, change: impl FnOnce(&mut LockScene)) {
    let mut f = lock_scene(10.0, 20.0, center, range, None);
    let due = admit(&mut f);
    change(&mut f);
    f.system.tick(due);
    expect_lock_refusal(&mut f);
}

#[test]
fn stationary_range_shrink_drops_on_existing_tick() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    complete_state(&f);
    republish_range(&mut f, 200.0, 100.0);
    f.system.tick(1100);
    assert_eq!(f.system.current_time(), 1);
    assert!(!has_target(f.character, f.target));
    assert_eq!(f.owner_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("lost"), Value::Int(f.target), Value::None]));
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
    f.system.tick(1200);
    assert!(f.owner_rx.try_recv().is_err());
    republish_range(&mut f, 100.0, 200.0);
    f.system.tick(1300);
    assert!(!has_target(f.character, f.target));
    assert!(f.owner_rx.try_recv().is_err());
}

#[test]
fn stationary_range_shrink_notifies_announced_target_once() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    complete_state(&f);
    state().announced_locks.insert((f.character, f.target), (f.ship, f.target_pilot));
    republish_range(&mut f, 200.0, 100.0);
    f.system.tick(1100);
    assert!(!has_target(f.character, f.target));
    assert_eq!(f.owner_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("lost"), Value::Int(f.target), Value::None]));
    assert_eq!(f.target_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("otherlost"), Value::Int(f.ship), Value::None]));
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
    f.system.tick(1200);
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
}

#[test]
fn admission_counts_source_radius_in_surface_gap() {
    assert!(admission(10.0, 20.0, 129.0, 100.0).is_ok());
}

#[test]
fn admission_refuses_surface_equality() {
    expect_range_refusal(admission(0.0, 20.0, 120.0, 100.0), 100.0, 100.0);
}

#[test]
fn admission_refuses_overlap_without_range() {
    expect_range_refusal(admission(10.0, 20.0, 0.0, 0.0), 0.0, 0.0);
}

#[test]
fn admission_refuses_beyond_surface_range() {
    let Err(CallError::User { msg, .. }) = admission(10.0, 20.0, 131.0, 100.0) else { panic!("expected a lock range refusal") };
    assert_eq!(msg, messages::MSG_CUSTOM_NOTIFY);
}

#[test]
fn completion_counts_source_radius_in_surface_gap() {
    let mut f = lock_scene(10.0, 20.0, 129.0, 100.0, None);
    complete(&mut f);
    expect_add(&mut f);
}

#[test]
fn completion_refuses_surface_equality() {
    let mut f = lock_scene(0.0, 20.0, 120.0, 100.0, None);
    complete(&mut f);
    expect_lock_refusal(&mut f);
}

#[test]
fn completion_uses_fresh_fitted_range_not_snapshot() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    republish_range(&mut f, 200.0, 100.0);
    complete(&mut f);
    expect_lock_refusal(&mut f);
}

#[test]
fn completion_refuses_beyond_surface_range() {
    let mut f = lock_scene(10.0, 20.0, 131.0, 100.0, None);
    complete(&mut f);
    expect_lock_refusal(&mut f);
}

/// One lock completes while the limit is 2. The next real admission is still
/// pending when the ship limit, then the pilot limit, drops to 1. Completion
/// reads that current limit and refuses. The completed lock stays.
#[test]
fn completion_uses_current_ship_and_pilot_limit() {
    let mut f = lock_scene(10.0, 20.0, 100.0, 200.0, None);
    let held = f.target;
    let due = admit(&mut f);
    f.system.tick(due);
    expect_add(&mut f);
    let second = f.ship + 20;
    f.system.insert(placed_ball(second, Some(f.target_pilot), 20.0, 100.0));
    f.target = second;
    let due = admit(&mut f);
    publish_ship_limits(&mut f, 200.0, 200.0, 1.0);
    f.system.tick(due);
    expect_lock_refusal(&mut f);
    assert!(has_target(f.character, held), "a tightened ship limit does not evict the completed lock");
    publish_ship_limits(&mut f, 200.0, 200.0, 5.0);
    assert_eq!(f.system.with_combat_fit(f.ship, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_MAX_LOCKED_TARGETS)), Some(5.0));
    assert_eq!(f.system.with_combat_fit(f.ship, |fit, _, _| fit.dogma.value(Key::Char, ATTR_MAX_LOCKED_TARGETS)), Some(2.0));
    let due = admit(&mut f);
    let generation = f.system.persistent_generation(f.ship).unwrap();
    assert!(f.system.publish_character_inputs(f.ship, f.character, generation, &pilot_limit_inputs(1.0)));
    publish_scene_prefix(&mut f.system, false);
    assert_eq!(f.system.with_combat_fit(f.ship, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_MAX_LOCKED_TARGETS)), Some(5.0));
    assert_eq!(f.system.with_combat_fit(f.ship, |fit, _, _| fit.dogma.value(Key::Char, ATTR_MAX_LOCKED_TARGETS)), Some(1.0));
    assert!(f.owner_rx.try_recv().is_err(), "character limit publishes no ship row");
    f.system.tick(due);
    expect_lock_refusal(&mut f);
    assert!(has_target(f.character, held), "a tightened pilot limit does not evict the completed lock");
    f.target = held;
}

#[test]
fn admission_refuses_target_outside_scene() {
    let mut f = lock_scene(10.0, 20.0, 100_000_000.0, 200_000_000.0, None);
    assert!(!f.system.same_bubble(f.ship, f.target) && !f.system.visible_to(f.character, f.target));
    let Err(CallError::User { msg, .. }) = admission_in_system(&mut f) else { panic!("expected a targeting refusal") };
    assert_eq!(msg, messages::MSG_TARGETING_ATTEMPT_CANCELLED);
}

#[test]
fn cross_bubble_lock_drops_on_existing_tick() {
    let mut f = lock_scene(10.0, 20.0, 100_000_000.0, 200_000_000.0, None);
    assert!(!f.system.same_bubble(f.ship, f.target) && !f.system.visible_to(f.character, f.target));
    complete_state(&f);
    f.system.tick(1100);
    assert!(!has_target(f.character, f.target));
    assert_eq!(f.owner_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("lost"), Value::Int(f.target), Value::None]));
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
}

#[test]
fn authorized_global_target_locks_across_bubbles() {
    let mut f = lock_scene(10.0, 20.0, 100_000_000.0, 200_000_000.0, Some((GLOBAL_TARGET_TYPE, GROUP_SUN)));
    assert!(!f.system.same_bubble(f.ship, f.target) && f.system.visible_to(f.character, f.target));
    assert!(admission_in_system(&mut f).is_ok());
    complete(&mut f);
    expect_add(&mut f);
    f.system.tick(1100);
    assert!(has_target(f.character, f.target));
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
}

#[test]
fn admitted_lock_completes_on_schedule_then_drops_after_shrink() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    let due = admit(&mut f);
    let mid = (f.system.now_ms() + due) / 2;
    f.system.tick(mid);
    republish_range(&mut f, 200.0, 300.0);
    f.system.tick(due - 1);
    assert!(!has_target(f.character, f.target));
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
    assert!(f.ui_rx.try_recv().is_err());
    f.system.tick(due);
    expect_add(&mut f);
    republish_range(&mut f, 300.0, 100.0);
    f.system.tick(due + 1);
    assert!(!has_target(f.character, f.target));
    assert_eq!(f.owner_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("lost"), Value::Int(f.target), Value::None]));
    assert_eq!(f.target_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("otherlost"), Value::Int(f.ship), Value::None]));
    assert!(f.owner_rx.try_recv().is_err());
}

#[test]
fn pending_attempt_dies_when_its_admission_world_changes() {
    fenced(130.0, 200.0, |f| {
        f.system.insert(placed_ball(f.ship, Some(f.character), 10.0, 0.0));
        install_limits(&mut f.system, f.ship, 200.0, 5.0, 5.0);
    });
    fenced(130.0, 200.0, |f| {
        f.system.insert(placed_ball(f.target, Some(f.target_pilot), 20.0, 130.0));
    });
    fenced(130.0, 200.0, |f| {
        f.system.command(f.target, |b, _, _| { b.pos = [231.0, 0.0, 0.0]; vec![] });
        publish_scene_prefix(&mut f.system, false);
        assert!(f.system.same_bubble(f.ship, f.target));
    });
    fenced(130.0, 200_000_000.0, |f| {
        f.system.command(f.target, |b, _, _| { b.pos = [100_000_000.0, 0.0, 0.0]; vec![] });
        publish_scene_prefix(&mut f.system, false);
        assert!(!f.system.visible_to(f.character, f.target));
    });
    fenced(130.0, 200.0, |f| { assert!(f.system.remove_ball(f.target).is_some()); });
    fenced(130.0, 200.0, |f| {
        f.system.command(f.target, |b, _, _| { b.cloak = 1; vec![] });
        publish_scene_prefix(&mut f.system, false);
        assert!(!f.system.visible_to(f.character, f.target));
    });
}

#[test]
fn stale_timer_neither_cancels_nor_completes_a_relock() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    let old_due = admit(&mut f);
    let old_attempt = f.attempt;
    cancel_target(f.character, f.target);
    assert_eq!(f.ui_rx.try_recv().unwrap(), crate::client::target_lock_failure(f.character, f.target, old_attempt));
    f.system.tick(old_due - 1);
    let new_due = admit(&mut f);
    assert_ne!(f.attempt, old_attempt);
    f.system.tick(old_due);
    assert!(state().locking.get(&(f.character, f.target)).is_some_and(|lock| lock.attempt == f.attempt));
    assert!(!has_target(f.character, f.target));
    assert!(f.ui_rx.try_recv().is_err());
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
    f.system.tick(new_due);
    expect_add(&mut f);
}

#[test]
fn commanded_motion_holds_then_loses_lock_at_strict_boundary() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    complete_state(&f);
    for (center, kept) in [(229.0, true), (230.0, false)] {
        f.system.command(f.target, move |ball, _, _| { ball.pos = [center, 0.0, 0.0]; vec![] });
        publish_scene_prefix(&mut f.system, false);
        assert!(f.system.same_bubble(f.ship, f.target));
        f.system.tick(f.system.now_ms() + 100);
        assert_eq!(has_target(f.character, f.target), kept);
    }
    assert_eq!(f.owner_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("lost"), Value::Int(f.target), Value::None]));
    f.system.tick(f.system.now_ms() + 100);
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
}

#[test]
fn global_targets_still_need_scene_range_not_the_flag() {
    let mut equal = lock_scene(10.0, 20.0, 100_000_000.0, 99_999_970.0, Some((GLOBAL_TARGET_TYPE, GROUP_SUN)));
    assert!(equal.system.visible_to(equal.character, equal.target));
    expect_range_refusal(admission_in_system(&mut equal), 99_999_970.0, 99_999_970.0);
    let mut wreck = lock_scene(10.0, 20.0, 100_000_000.0, 200_000_000.0, Some((GLOBAL_TARGET_TYPE, GROUP_WRECK)));
    assert!(!wreck.system.visible_to(wreck.character, wreck.target));
    let Err(CallError::User { msg, .. }) = admission_in_system(&mut wreck) else { panic!("expected a targeting refusal") };
    assert_eq!(msg, messages::MSG_TARGETING_ATTEMPT_CANCELLED);
}

#[test]
fn tick_sweep_removes_only_failed_locks_and_their_projections() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    complete_state(&f);
    let (kept, pending) = (f.target + 3, f.target + 4);
    f.system.insert(placed_ball(kept, None, 20.0, 50.0));
    f.system.insert(placed_ball(pending, None, 20.0, 50.0));
    {
        let mut st = state();
        st.targets.entry(f.character).or_default().insert(kept);
        st.capacitor.insert(f.ship, (123.0, 456));
        assert!(st.begin_lock(f.ship, f.character, pending, NEXT_LOCK.fetch_add(1, Ordering::Relaxed), f.system.now_ms(), None));
    }
    let mut g = lock_scene(10.0, 20.0, 50.0, 200.0, None);
    complete_state(&g);
    f.system.upsert_projection(f.target, Projection { source_ship: f.ship, source: crate::services::effects::projection::ProjectionSource::Module(f.target + 5), source_type: 1, effect_id: 1,
        kind: EffectKind::Projected { jamming: JammingType::Webify }, until_ms: i64::MAX, values: vec![], charge_values: vec![], charge_type: None, resistance_attribute: None, scramble: None });
    republish_range(&mut f, 200.0, 100.0);
    f.system.tick(1100);
    assert!(!has_target(f.character, f.target));
    assert!(has_target(f.character, kept));
    assert!(state().locking.contains_key(&(f.character, pending)));
    assert_eq!(state().capacitor.get(&f.ship), Some(&(123.0, 456)));
    assert!(f.system.projections_on(f.target).is_empty());
    assert!(has_target(g.character, g.target));
    assert_eq!(f.owner_rx.try_recv().unwrap(), ("OnTarget".to_string(), vec![Value::str("lost"), Value::Int(f.target), Value::None]));
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
    assert!(g.owner_rx.try_recv().is_err());
    assert!(g.target_rx.try_recv().is_err());
}

/// A range failure that is still queued when an internal successor is admitted
/// must still deliver the original UI answer after that successor fails.
#[test]
fn range_failure_with_internal_successor_keeps_original_ui_answer() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    let due = admit(&mut f);
    let delay = due - f.system.now_ms();
    let failed_attempt = f.attempt;
    republish_range(&mut f, 200.0, 100.0);
    f.system.tick(due);
    assert!(!state().locking.contains_key(&(f.character, f.target)));
    assert!(!has_target(f.character, f.target));
    republish_range(&mut f, 100.0, 200.0);
    let internal = request(&f, None);
    assert!(matches!(add_in_system(&mut f.system, f.sde.as_ref(), internal), LockAdmission::Complete(Ok(_))));
    let successor = state().locking[&(f.character, f.target)].attempt;
    assert_ne!(successor, failed_attempt);
    assert!(state().locking[&(f.character, f.target)].ui_owner.is_none());
    let failure = f.ui_rx.try_recv().expect("original UI failure is queued");
    assert_eq!(failure, crate::client::target_lock_failure(f.character, f.target, failed_attempt));
    let failed = crate::client::TargetLockFailure {
        character: f.character,
        target: f.target,
        attempt: failed_attempt,
    };
    let mut emitted = 0;
    let delivered = with_pending_failure_current(failed, || emitted += 1);
    assert_eq!(state().locking[&(f.character, f.target)].attempt, successor);
    republish_range(&mut f, 200.0, 100.0);
    f.system.tick(f.system.now_ms() + delay);
    assert!(!state().locking.contains_key(&(f.character, f.target)));
    assert!(!has_target(f.character, f.target));
    assert!(f.ui_rx.try_recv().is_err());
    assert!(f.owner_rx.try_recv().is_err());
    assert!(f.target_rx.try_recv().is_err());
    assert!(delivered, "original UI failure suppressed by internal successor");
    assert_eq!(emitted, 1);
}

/// A UI request that dedupes onto an internal pending attempt keeps that
/// attempt's identity; a queued failure from the older attempt stays dropped.
#[test]
fn internal_successor_adopted_by_ui_keeps_its_attempt() {
    let mut f = lock_scene(10.0, 20.0, 130.0, 200.0, None);
    let old_attempt = f.attempt;
    state().locking.remove(&(f.character, f.target));
    let internal = request(&f, None);
    assert!(matches!(add_in_system(&mut f.system, f.sde.as_ref(), internal), LockAdmission::Complete(Ok(_))));
    let attempt = state().locking[&(f.character, f.target)].attempt;
    assert_ne!(attempt, old_attempt);
    let (ui, ui_rx) = channel();
    f.ui_rx = ui_rx;
    let adopted = request(&f, Some(ui));
    assert!(matches!(add_in_system(&mut f.system, f.sde.as_ref(), adopted), LockAdmission::Complete(Ok(_))));
    assert_eq!(state().locking[&(f.character, f.target)].attempt, attempt);
    assert!(state().locking[&(f.character, f.target)].ui_owner.is_some());
    let dedupe = request(&f, None);
    assert!(matches!(add_in_system(&mut f.system, f.sde.as_ref(), dedupe), LockAdmission::Complete(Ok(_))));
    assert!(state().locking[&(f.character, f.target)].ui_owner.is_some());
    let stale = crate::client::TargetLockFailure {
        character: f.character,
        target: f.target,
        attempt: old_attempt,
    };
    assert!(!with_pending_failure_current(stale, || panic!("stale failure emitted")));
    assert!(f.ui_rx.try_recv().is_err());
    assert_eq!(state().locking[&(f.character, f.target)].attempt, attempt);
}

#[test]
fn reserved_transition_refuses_completion_and_a_missing_record_does_not() {
    let mut reserved = lock_scene(10.0, 20.0, 50.0, 200.0, None);
    install_limits(&mut reserved.system, reserved.target, 200.0, 5.0, 5.0);
    let due = admit(&mut reserved);
    let transition = reserved.system.begin_condition_transitions(&[reserved.target]).expect("target transition");
    reserved.system.tick(due);
    expect_lock_refusal(&mut reserved);
    drop(transition);
    let mut open = lock_scene(10.0, 20.0, 50.0, 200.0, None);
    let due = admit(&mut open);
    assert!(open.system.combat_phase(open.target).is_none());
    open.system.tick(due);
    expect_add(&mut open);
}
struct ReceiptScene {
    db: crate::db::Db,
    sde: Arc<infinity_sde::Sde>,
    world: Arc<crate::space::World>,
    system_id: i64,
    fixture: crate::services::tests::fixture::ShipFixture,
    target: i64,
    created_at: i64,
    deadline: i64,
    owner: NotifyTx,
    owner_rx: NotifyRx,
}

async fn receipt_scene() -> ReceiptScene {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let system_id = sde.map.systems().find(|system| system.constellation_id.is_some_and(|id| sde.map.constellation(id).is_some()) && system.region_id.is_some_and(|id| sde.map.region(id).is_some())).expect("SDE system with complete ancestry").solar_system_id;
    let capsule_type = sde.types.iter().find(|t| t.group_id == Some(infinity_core::consts::GROUP_CAPSULE)).expect("capsule type").type_id;
    let fixture = crate::services::tests::fixture::create_ship(&db, capsule_type, crate::services::tests::fixture::ShipLocation::Space { system: system_id }, &[]).await.unwrap();
    let target_type = sde.types.iter().find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_ENTITY) && t.published == Some(true)).map(|t| t.type_id).unwrap_or(capsule_type);
    let target: i64 = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,0,1,true) RETURNING item_id", &[&target_type, &fixture.character, &system_id]).await.unwrap().get("item_id");
    let created_at = infinity_core::time::filetime_now();
    let deadline = created_at + infinity_core::consts::RECLONER_ARRIVAL_PROTECTION;
    let arrival = infinity_storage::dao::characters::clones::ArrivalRow {
        character_id: fixture.character, capsule_id: fixture.ship, source_capsule_id: fixture.ship + 9,
        kind: infinity_storage::dao::characters::clones::ArrivalKind::Recloner { protection_until: deadline, consumed: false, action: None },
        carrier_ship_id: fixture.ship + 7, solar_system_id: system_id, x: 0.0, y: 0.0, z: 0.0, created_at,
    };
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    let (owner, owner_rx) = channel();
    world.register_pilot(fixture.character, owner.clone());
    let mut capsule = placed_ball(fixture.ship, Some(fixture.character), 10.0, 0.0);
    capsule.type_id = capsule_type;
    let mut target_ball = placed_ball(target, None, 20.0, 50.0);
    target_ball.type_id = target_type;
    target_ball.char_id = None;
    world.add_ship(system_id, capsule).await.unwrap();
    world.add_ship(system_id, target_ball).await.unwrap();
    infinity_storage::dao::characters::clones::record_arrival(&db, &arrival).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=NULL, solar_system_id=$2, ship_id=$3 WHERE character_id=$1", &[&fixture.character, &system_id, &fixture.ship]).await.unwrap();
    world.with(system_id, {
        let arrival = arrival.clone();
        let ship = fixture.ship;
        move |s| {
            install_limits(s, ship, 200.0, 2.0, 2.0);
            s.install_recloner_arrival(arrival);
        }
    }).await.unwrap();
    ReceiptScene { db, sde, world, system_id, fixture, target, created_at, deadline, owner, owner_rx }
}

async fn close_receipt(scene: ReceiptScene) {
    scene.world.remove_ball(scene.system_id, scene.target).await;
    scene.db.execute("DELETE FROM game.items WHERE item_id=$1 AND owner_id=$2", &[&scene.target, &scene.fixture.character]).await.unwrap();
    crate::services::tests::fixture::cleanup_ship(&scene.db, Some(&scene.world), scene.fixture).await.unwrap();
}

/// Reserve the pending lock without scheduling consume. The balls and limits
/// are already installed; this records only the attempt the recovery applies.
fn reserve_lock(s: &mut System, sde: &infinity_sde::Sde, scene_ship: i64, scene_character: i64, system_id: i64, target: i64, notify: NotifyTx) -> Option<Arc<crate::space::recloner::actions::ArrivalAction>> {
    let request = super::LockRequest { character: scene_character, ship: scene_ship, system: system_id, target, silent: false, owner: None, ui_owner: None, notify };
    let (target_type, target_radius) = s.ball(target).map(|b| (b.type_id, f64::from(b.radius))).unwrap_or((0, 0.0));
    let delay = crate::space::lock_time_ms(s.with_combat_fit(scene_ship, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_SCAN_RESOLUTION)).unwrap_or(1.0), attr(sde, target_type, ATTR_SIGNATURE_RADIUS, target_radius));
    let attempt = NEXT_LOCK.fetch_add(1, Ordering::Relaxed);
    let (source, target_token) = s.capture_ball(scene_ship).zip(s.capture_ball(target))?;
    if !state().begin_lock(scene_ship, scene_character, target, attempt, s.now_ms(), None) { return None; }
    let prepared = super::PreparedLock { request, attempt, source, target: target_token, delay };
    s.begin_arrival_action(scene_ship, crate::space::recloner::actions::PreparedArrivalOperation::Lock(prepared))
}
async fn assert_receipt_lock(world: &crate::space::World, db: &crate::db::Db, system_id: i64, character: i64, ship: i64, target: i64, created_at: i64, deadline: i64, owner_rx: &mut NotifyRx) {
    let delay = world.with(system_id, move |s| {
        let signature = s.ball(target).map(|ball| attr(s.sde().expect("projection sde"), ball.type_id, ATTR_SIGNATURE_RADIUS, f64::from(ball.radius))).unwrap_or(1.0);
        let scan = s.with_combat_fit(ship, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_SCAN_RESOLUTION)).unwrap_or(1.0);
        crate::space::lock_time_ms(scan, signature)
    }).await.unwrap();
    assert!(world.after(system_id, delay.saturating_add(1_000)).await, "system actor stopped before lock completion");
    assert!(has_target(character, target), "the accepted lock is the player's target");
    let mut notices = Vec::new();
    while let Ok(notice) = owner_rx.try_recv() { notices.push(notice); }
    assert!(notices.iter().any(|(event, args)| event == "OnTarget" && args.as_slice() == [Value::str("add"), Value::Int(target)]), "owner receives the accepted lock notice");
    let identity = infinity_storage::dao::characters::clones::ArrivalIdentity { character, capsule: ship, source_capsule: ship + 9, created_at };
    let consumed = infinity_storage::dao::characters::clones::arrival_by_identity(db, identity).await.unwrap().unwrap();
    assert!(matches!(consumed.kind, infinity_storage::dao::characters::clones::ArrivalKind::Recloner { protection_until, consumed: true, action: Some(token) } if protection_until == deadline && token > 0));
}


/// One protected manual lock on a real system actor: the first admission
/// reserves the receipt, a duplicate opens no second consume, and the actor's
/// own timer publishes the accepted lock while the original deadline stays.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database with SDE"]
async fn protected_manual_lock_reserves_once_and_resolves_the_receipt() {
    let mut scene = receipt_scene().await;
    let (db, sde, world, owner) = (scene.db.clone(), scene.sde.clone(), scene.world.clone(), scene.owner.clone());
    let (system_id, character, ship, target, created_at, deadline) = (scene.system_id, scene.fixture.character, scene.fixture.ship, scene.target, scene.created_at, scene.deadline);
    let outcome = crate::tests::catch_scenario(async {
        let pending = world.with(system_id, {
            let sde = sde.clone();
            let request = super::LockRequest { character, ship, system: system_id, target, silent: false, owner: None, ui_owner: None, notify: owner.clone() };
            move |s| add_in_system(s, sde.as_ref(), request)
        }).await.unwrap();
        let LockAdmission::Pending { completion, .. } = pending else { panic!("protected admission reserves the receipt"); };
        let duplicate = world.with(system_id, {
            let sde = sde.clone();
            let request = super::LockRequest { character, ship, system: system_id, target, silent: false, owner: None, ui_owner: None, notify: owner.clone() };
            move |s| add_in_system(s, sde.as_ref(), request)
        }).await.unwrap();
        assert!(matches!(duplicate, LockAdmission::Complete(Ok(_))));
        assert!(matches!(completion.await, Ok(Ok(crate::space::recloner::actions::Resolution::Applied))));
        assert_receipt_lock(&world, &db, system_id, character, ship, target, created_at, deadline, &mut scene.owner_rx).await;
    }).await;
    close_receipt(scene).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

/// A consumed receipt wakes through the pending callback with no consume
/// worker ever launched. The prepared lock applies once and keeps the
/// original deadline.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database with SDE"]
async fn consumed_receipt_recovers_the_prepared_lock_without_a_worker() {
    let mut scene = receipt_scene().await;
    let (db, sde, world, owner) = (scene.db.clone(), scene.sde.clone(), scene.world.clone(), scene.owner.clone());
    let (system_id, character, ship, target, deadline) = (scene.system_id, scene.fixture.character, scene.fixture.ship, scene.target, scene.deadline);
    let created_at = scene.created_at;
    let outcome = crate::tests::catch_scenario(async {
        let action = world.with(system_id, {
            let sde = sde.clone();
            move |s| reserve_lock(s, sde.as_ref(), ship, character, system_id, target, owner)
        }).await.unwrap().expect("reserved lock");
        let identity = action.identity;
        assert!(infinity_storage::dao::characters::clones::consume_arrival(&db, identity, system_id, deadline, action.action_token()).await.unwrap());
        let token = action.token;
        let generation = action.generation;
        drop(action);
        assert!(world.with(system_id, move |s| s.release_pending_combat(ship, token, generation)).await.unwrap());
        let claimed = world.with(system_id, |s| s.claim_pending_combat()).await.unwrap();
        assert_eq!(claimed.len(), 1);
        let crate::space::combat::PendingCombat::ArrivalAction { callback, .. } = claimed.into_iter().next().unwrap().1 else { panic!("claimed arrival"); };
        callback().await;
        assert_receipt_lock(&world, &db, system_id, character, ship, target, created_at, deadline, &mut scene.owner_rx).await;
    }).await;
    close_receipt(scene).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
