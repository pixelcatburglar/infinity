//! Permanent coverage for the tracked activations in `super`: pure
//! state transitions here, in-space consumer and boundary scenarios in the
//! child files, sharing the fixture and helpers below.
use infinity_core::time::{now_ms};
use super::*;
use crate::client::Client;
use infinity_storage::dao::items::dogma as item_dogma;
use infinity_sde::Sde;
pub(super) use crate::services::effects::tests::fixture::{self as effects_fixture, fitted_attr, module_online, ship_info_item, effect_name, activate_args, DURATION_MS, InSpace, in_space, teardown};
use crate::services::effects::tests::fixture::fx_count;
use crate::services::tests::fixture::ShipItemSpec;
use infinity_service::call::CallResult;
use infinity_core::consts::{self, CATEGORY_MODULE};
use infinity_core::consts::dogma::ATTR_DISALLOW_REPEATING_ACTIVATION;
/// Bounded fitted values keep every wait short in real time.
const DELAY_MS: f64 = 2_000.0;

#[test]
fn admission_refuses_a_live_cooldown_and_expires_due_records() {
    let mut st = combat::State::default();
    let (module, type_id) = (42_001_i64, 9_i32);
    let now = now_ms();
    st.active_cycles.insert(module, ActiveCycle::Cooling { stopped: now - 500, deadline: now + 60_000 });
    st.cycle_deadlines.insert((now + 60_000, module));
    let Err(CallError::User { msg, dict }) = admission(&mut st, module, type_id) else { panic!("live cooling must refuse") };
    assert_eq!(msg, messages::MSG_MODULE_REACTIVATION_DELAYED);
    let lookup = |key: &str| dict.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let delay = lookup("delay").and_then(|v| v.as_float()).expect("delay entry");
    assert!(delay > 0.0 && delay <= 60.0, "remaining seconds: {delay}");
    assert_eq!(lookup("itemID").and_then(|v| v.as_int()), Some(module));
    assert!(lookup("timeSinceLastStop").and_then(|v| v.as_int()).is_some_and(|v| v >= 0));
    assert!(matches!(lookup("item"), Some(Value::Tuple(t)) if t.last().and_then(Value::as_int) == Some(i64::from(type_id))));
    st.active_cycles.insert(module, ActiveCycle::Cooling { stopped: now - 120_000, deadline: now - 1 });
    st.cycle_deadlines.clear(); st.cycle_deadlines.insert((now - 1, module));
    assert!(admission(&mut st, module, type_id).is_ok(), "expired deadline admits");
    assert!(!st.active_cycles.contains_key(&module) && st.cycle_deadlines.is_empty(), "record and index dropped");
}

#[test]
fn stopped_fences_on_the_record_generation() {
    let (module, ship, now) = (43_001_i64, 8_i64, now_ms());
    let (a, b) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let running = |generation: &Arc<AtomicBool>, delay_ms: i64| ActiveCycle::Running { generation: generation.clone(), owner: 1, ship, effect: i64::from(EFFECT_ASSAULT_DAMAGE_CONTROL), membership: 0, start: now - 1_000, duration_ms: DURATION_MS, delay_ms, repeat: 0, cyno: None, bridge: None };
    let mut st = combat::State::default();
    st.active_cycles.insert(module, running(&a, 2_000));
    stopped(now, &mut st, module, &b);
    assert!(matches!(st.active_cycles.get(&module), Some(ActiveCycle::Running { generation, .. }) if Arc::ptr_eq(generation, &a)),
        "a stale generation leaves the record");
    assert!(st.cycle_deadlines.is_empty());
    stopped(now, &mut st, module, &a);
    assert!(matches!(st.active_cycles.get(&module), Some(ActiveCycle::Cooling { stopped: s, deadline: d }) if *s == now && *d == now + 2_000));
    assert_eq!(st.cycle_deadlines.len(), 1);
    assert!(st.cycle_deadlines.contains(&(now + 2_000, module)));
    st.active_cycles.insert(module, running(&a, 0));
    stopped(now, &mut st, module, &a);
    assert!(!st.active_cycles.contains_key(&module), "zero delay leaves no record");
    st.cycle_deadlines.clear(); let pending = Arc::new(AtomicBool::new(false));
    st.active_cycles.insert(module, ActiveCycle::Pending { generation: pending.clone(), ship, effect: i64::from(EFFECT_ASSAULT_DAMAGE_CONTROL) });
    stopped(now, &mut st, module, &pending);
    assert!(!st.active_cycles.contains_key(&module) && st.cycle_deadlines.is_empty(), "pending cancels without cooldown");
}

#[test]
fn register_replaces_a_cooling_record_and_drops_its_index() {
    let mut st = combat::State::default();
    let (module, ship) = (44_001_i64, 9_i64);
    st.active_cycles.insert(module, ActiveCycle::Cooling { stopped: 1, deadline: 2_000 });
    st.cycle_deadlines.insert((2_000, module));
    let generation = Arc::new(AtomicBool::new(false));
    register(&mut st, module, ship, i64::from(EFFECT_ASSAULT_DAMAGE_CONTROL), &generation);
    assert!(st.cycle_deadlines.is_empty());
    assert!(matches!(st.active_cycles.get(&module), Some(ActiveCycle::Pending { generation: g, ship: s, effect: e })
        if Arc::ptr_eq(g, &generation) && *s == ship && *e == i64::from(EFFECT_ASSAULT_DAMAGE_CONTROL)));
}

/// The module's duration-bounded record in shared combat state.
#[derive(Debug, PartialEq)]
pub(super) enum Record { None, Pending, Running, Cooling { deadline: i64 } }

pub(super) fn record(module: i64) -> Record {
    match combat::state().active_cycles.get(&module) {
        None => Record::None,
        Some(ActiveCycle::Pending { .. }) => Record::Pending,
        Some(ActiveCycle::Running { .. }) => Record::Running,
        Some(ActiveCycle::Cooling { deadline, .. }) => Record::Cooling { deadline: *deadline },
    }
}
/// The ship attributes one consumer must lower through `ShipGetInfo`: the
/// assault damage control and hull energizer lower their resonance operands,
/// the suppressor lowers the ship's signature radius.
pub(super) fn watched(sde: &Sde, effect: i32, module: i64, ship: i64) -> Vec<(i64, i32)> {
    sde.dogma.effect(effect).expect("effect").modifiers().iter()
        .filter(|m| m.func == "ItemModifier")
        .map(|m| {
            let item = match m.domain.as_str() {
                "itemID" => module,
                "shipID" => ship,
                domain => panic!("unsupported consumer modifier domain {domain}"),
            };
            (item, m.modified)
        })
        .collect()
}

/// The first published module type carrying the consumer effect that the
/// activation path would admit.
pub(super) fn module_type(sde: &Sde, effect: i32) -> i32 {
    let resolved = crate::services::effects::registry::resolve(sde, effect).expect("consumer effect resolves");
    assert!(resolved.manually_activatable(), "consumer effect {effect} must be manually activatable");
    sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE)
        && t.effects().iter().any(|e| e.effect_id == effect)
        && crate::services::effects::registry::activation_in_scope(sde, t.type_id, resolved.kind))
        .map(|t| t.type_id).expect("published module carrying the consumer effect")
}

/// Pending notifications collected so far.
pub(super) fn drain(rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>) -> Vec<(String, Vec<Value>)> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

/// `OnGodmaShipEffect` rows for (module, effect) with the given start flag.
pub(super) fn godma(ev: &[(String, Vec<Value>)], module: i64, effect: i64, start: i64) -> usize {
    ev.iter().filter(|(n, a)| n == "OnGodmaShipEffect" && a.first() == Some(&Value::Int(module))
        && a.get(1).and_then(Value::as_int) == Some(effect)
        && a.get(3).and_then(Value::as_int) == Some(start)).count()
}

/// Bounded wait: polls the condition once per 100 ms actor advance up to `ms`.
pub(super) async fn until(world: &crate::space::World, system: i64, ms: u64, mut ready: impl FnMut() -> bool) {
    for _ in 0..ms / 100 {
        if ready() { return; }
        assert!(world.after(system, 100).await, "system actor stopped");
    }
    assert!(ready(), "condition not met within {ms} ms");
}


/// The effect IDs the module's `activeEffects` lists through `ShipGetInfo`.
pub(super) async fn active_effects(client: &mut Client, item: i64) -> Vec<i64> {
    let fields = ship_info_item(client, item).await;
    let Some(Value::Dict(active)) = fields.get("activeEffects") else { panic!("activeEffects") };
    active.iter().filter_map(|(k, _)| k.as_int()).collect()
}

/// The bound ship-inventory `Add` to cargo, which is how the fitting window
/// removes a module.
pub(super) async fn unfit(client: &mut Client, module: i64, ship: i64) -> CallResult {
    let bind = Value::tuple([Value::Int(ship)]);
    let kwargs = Value::dict([("flag", Value::Int(i64::from(consts::FLAG_CARGO)))]);
    let args = [Value::Int(module), Value::Int(ship)];
    crate::services::dispatch(client, &infinity_service::call::Call { request: None,
        service: crate::services::inventory::INVENTORY, method: "Add",
        args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&bind) }).await
}


/// Fixture in space, the body under `catch_scenario`, torn down before a panic unwinds.
pub(super) async fn scenario(effect: i32, body: impl std::ops::AsyncFnOnce(&mut InSpace, &std::sync::Arc<Sde>, &crate::db::Db)) {
    scenario_spec(effect, &[(infinity_core::consts::dogma::ATTR_REACTIVATION_DELAY, DELAY_MS), (ATTR_DISALLOW_REPEATING_ACTIVATION, 1.0)], &[], body).await
}

/// `scenario` with explicit module attribute overrides and extra created items.
/// Modes drop the reactivation-delay and disallow-repeat overrides and may add
/// `disallowEarlyDeactivation` or a second watched module.
pub(super) async fn scenario_spec(effect: i32, attrs: &[(i32, f64)], extra: &[ShipItemSpec<'_>],
    body: impl std::ops::AsyncFnOnce(&mut InSpace, &std::sync::Arc<Sde>, &crate::db::Db)) {
    scenario_in(effect, attrs, extra, |_| None, body).await
}

/// `scenario_spec` rooted in the system a caller-supplied selector picks from
/// the loaded map: consumers whose admission depends on the system's own
/// security class or celestials, such as the micro jump field generator.
pub(super) async fn scenario_in(effect: i32, attrs: &[(i32, f64)], extra: &[ShipItemSpec<'_>],
    pick: impl FnOnce(&Sde) -> Option<i64>,
    body: impl std::ops::AsyncFnOnce(&mut InSpace, &std::sync::Arc<Sde>, &crate::db::Db)) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let mut space = in_space(&db, &sde, module_type(&sde, effect), effect, attrs, extra, pick(sde.as_ref()), None).await;
    let result = crate::tests::catch_scenario(body(&mut space, &sde, &db)).await;
    teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// A real null-security system with mapped celestials, for consumers whose
/// admission refuses high- or positive-security space: the micro jump field
/// generator's `disallowInHighSec`, or an offensive effect whose untargeted
/// prepayment gate refuses outside null security.
pub(super) fn nullsec_system(sde: &Sde) -> Option<i64> {
    Some(sde.map.systems()
        .find(|system| system.security.is_some_and(|security| security <= 0.0)
            && sde.map.celestials(system.solar_system_id)
                .any(|celestial| celestial.x.is_some() && celestial.y.is_some() && celestial.z.is_some()))
        .expect("real null-security system with mapped celestials")
        .solar_system_id)
}


/// Published module types whose default effects include `effect`, in type order.
pub(super) fn published_links(sde: &Sde, effect: i32) -> Vec<i32> {
    let mut links = sde.types.iter().filter(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|linked| linked.effect_id == effect)).map(|ty| ty.type_id).collect::<Vec<_>>();
    links.sort_unstable();
    links
}

/// Current cargo quantity of one item; a missing row is empty.
pub(super) async fn quantity(db: &crate::db::Db, item: i64) -> i64 {
    db.query_opt("SELECT quantity FROM game.items WHERE item_id = $1", &[&item]).await.unwrap().map(|row| row.get("quantity")).unwrap_or(0)
}

/// The resident fit's rounded fuel requirement for one fitted module.
pub(super) async fn effective_units(space: &InSpace, module: i64) -> i64 {
    let (system, ship) = (space.system, space.fixture.ship);
    space.client.world.with(system, move |s| s.resident_fit(ship, |fit, _| {
        super::super::fuel::requirements(&fit.dogma, &[super::super::lifecycle::Module { id: module, type_id: 0, flag: 0 }], Vec::new()).expect("effective fuel").into_iter().map(|(_, units)| units).sum()
    })).await.unwrap().expect("resident fit")
}

/// The shared module activation used by the mode families.
pub(super) async fn activate(space: &mut InSpace, name: &str, module: i64) {
    effects_fixture::dogma_call(&mut space.client, "Activate", &[Value::Int(module), Value::str(name), Value::None, Value::Int(100)]).await.ok().expect("activate");
}


mod boundaries;
mod consumers;
mod bastion;
mod industrial;
mod triage;
mod siege;
#[cfg(feature = "tests-effects")]
mod panic;
mod microjump;
mod cyno;
mod auxiliary;
mod defender;
