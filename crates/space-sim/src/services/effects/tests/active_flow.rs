//! Real activation-flow observations shared by repair, resistance and turret tests.
use crate::services::effects::tests::fixture::{self, InSpace};
use marshal::Value;

pub(in crate::services::effects) type Events = Vec<(String, Vec<Value>)>;
pub(in crate::services::effects) fn drain(space: &mut InSpace) -> Events {
    std::iter::from_fn(|| space.rx.try_recv().ok()).collect()
}
pub(in crate::services::effects) async fn start(space: &mut InSpace, effect: i32) {
    let name = fixture::effect_name(&space.client.sde, effect);
    let args = fixture::activate_args(space, &name);
    fixture::dogma_call(&mut space.client, "Activate", &args).await.expect("activate");
}
pub(in crate::services::effects) async fn retired(space: &InSpace) {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while crate::services::combat::state().active.contains_key(&space.module) {
            assert!(space.client.world.after(space.system, 100).await);
        }
    }).await.expect("activation retirement");
}
pub(in crate::services::effects) async fn stop(space: &mut InSpace, effect: i32) {
    let name = fixture::effect_name(&space.client.sde, effect);
    let args = [Value::Int(space.module), Value::str(name)];
    fixture::dogma_call(&mut space.client, "Deactivate", &args).await.expect("deactivate");
    retired(space).await;
}
pub(in crate::services::effects) async fn events_until(space: &mut InSpace, done: impl Fn(&Events) -> bool) -> Events {
    let mut events = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            events.extend(drain(space));
            if done(&events) { break; }
            assert!(space.client.world.after(space.system, 100).await);
        }
    }).await.expect("player-visible notifications");
    events
}
pub(in crate::services::effects) async fn empty_capacitor(space: &InSpace) {
    use crate::services::combat::{self, groups_health};
    use infinity_core::consts::dogma::{ATTR_CAPACITOR_CAPACITY, ATTR_RECHARGE_RATE};
    let ship = space.fixture.ship;
    let (capacity, tau) = space.client.world.with(space.system, move |s| s.with_combat_fit(ship, |fit, key, _|
        (fit.dogma.value(key, ATTR_CAPACITOR_CAPACITY), fit.dogma.value(key, ATTR_RECHARGE_RATE))))
        .await.flatten().expect("capacitor basis");
    let cx = combat::ctx(&space.client).expect("pilot context");
    let snapshot = groups_health::capacitor_snapshot(&cx.db, &cx.world, cx.system_id, ship).await.unwrap().unwrap();
    assert!(groups_health::drain_capacitor(&cx, capacity, tau, snapshot.level));
}
/// `(item, attribute, old, new)` rows this event window published to `owner`.
pub(in crate::services::effects) fn macs(ev: &[(String, Vec<Value>)], owner: i64) -> Vec<(i64, i64, f64, f64)> {
    ev.iter().filter(|(n, _)| n == "OnModuleAttributeChanges").flat_map(|(_, a)| a.first().and_then(Value::items).unwrap_or(&[]).iter()
        .filter_map(move |r| { let f = r.items()?;
            if f.first() != Some(&Value::str("OnModuleAttributeChange")) || f.get(1) != Some(&Value::Int(owner)) { return None; }
            Some((f.get(2)?.as_int()?, f.get(3)?.as_int()?, f.get(6)?.as_float()?, f.get(5)?.as_float()?)) })).collect()
}
/// The (item, effect, start) `OnGodmaShipEffect` precedes the first MAC event.
pub(in crate::services::effects) fn ordered(ev: &[(String, Vec<Value>)], item: i64, effect: i64, start: i64) -> bool {
    let g = ev.iter().position(|(n, a)| n == "OnGodmaShipEffect" && a.first() == Some(&Value::Int(item)) && a.get(1).and_then(Value::as_int) == Some(effect) && a.get(3).and_then(Value::as_int) == Some(start));
    g.zip(ev.iter().position(|(n, _)| n == "OnModuleAttributeChanges")).is_some_and(|(g, m)| g < m)
}
