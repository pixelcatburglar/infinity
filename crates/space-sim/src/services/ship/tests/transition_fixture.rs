//! Shared real ship transition fixtures for combat and ship regressions.
use super::*;

/// Surface clearance used for shared station-approach placement.
pub(in crate::services) const APPROACH_CLEARANCE: f64 = 100.0;

pub(in crate::services) fn approach_candidates(position: infinity_core::vector::V3, offset: f64) -> impl Iterator<Item = infinity_core::vector::V3> {
    [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]]
        .into_iter().map(move |d| [position[0] + d[0] * offset, position[1] + d[1] * offset, position[2] + d[2] * offset])
}

pub(in crate::services) fn pose_clear(s: &space::System, ignored: &[i64], radius: f64, pos: infinity_core::vector::V3) -> bool {
    !s.balls().any(|other| !ignored.contains(&other.id) && other.massive && crate::space::collision::enabled()
        && other.cloak == 0 && other.mode != space::MODE_MISSILE
        && space::dist(other.position_at(s.now_ms()), pos) <= f64::from(other.radius) + radius)
}

pub(in crate::services) async fn place_stopped(world: &std::sync::Arc<space::World>, system: i64, ship: i64, point: infinity_core::vector::V3) -> bool {
    let (sent, received) = tokio::sync::oneshot::channel();
    world.with(system, move |s| s.command(ship, move |ball, _, s| {
        let clear = pose_clear(s, &[ship], f64::from(ball.radius), point);
        if clear { ball.pos = point; ball.vel = [0.0; 3]; ball.stop(); }
        let _ = sent.send(clear);
        Vec::new()
    })).await.expect("system actor");
    received.await.unwrap_or(false)
}

/// Stop `ship` at a collision-clear point `clearance` metres of surface gap from
/// `station`; acknowledged queued placement, then assert the sampled geometry.
pub(in crate::services) async fn approach_station(world: &std::sync::Arc<space::World>, system: i64, station: i64, ship: i64, clearance: f64) {
    let point = world.with(system, move |s| {
        let position = s.ball(station).expect("station ball").position_at(s.now_ms());
        let radius = f64::from(s.ball(ship).expect("ship ball").radius);
        let offset = f64::from(s.ball(station).unwrap().radius) + radius + clearance;
        approach_candidates(position, offset)
            .find(|&point| pose_clear(s, &[ship], radius, point))
    }).await.expect("system actor").expect("collision-clear approach direction");
    assert!(place_stopped(world, system, ship, point).await, "approach destination obstructed");
    let (gap, overlapped) = world.with(system, move |s| {
        let ship = s.ball(ship).expect("ship ball");
        let station = s.ball(station).expect("station ball");
        let pos = ship.position_at(s.now_ms());
        (space::dist(pos, station.position_at(s.now_ms())) - f64::from(ship.radius) - f64::from(station.radius),
            !pose_clear(s, &[ship.id], f64::from(ship.radius), pos))
    }).await.expect("system actor");
    assert!((if clearance > DOCKING_RANGE { gap > DOCKING_RANGE } else { gap > 0.0 && gap < DOCKING_RANGE })
        && !overlapped, "sampled surface gap {gap}, overlapped={overlapped}, requested clearance {clearance}");
}

#[cfg(any(feature = "tests-ships", feature = "tests-combat"))]
pub(in crate::services) async fn dock_at_station(client: &mut Client, identity: &Identity, system: i64, station: i64, ship: i64) {
    while let Some(until) = crate::services::crimewatch::weapons_timer(identity.char_id) {
        let remaining = until.saturating_sub(infinity_core::time::filetime_now()).max(0);
        let whole_ms = infinity_core::time::ms_from_filetime_ticks(remaining);
        let ticks_per_ms = infinity_core::time::filetime_ticks_from_ms(1.0);
        let millis = whole_ms + i64::from(remaining % ticks_per_ms != 0);
        tokio::time::sleep(std::time::Duration::from_millis(millis as u64)).await;
    }
    tokio::time::timeout(std::time::Duration::from_secs(30), approach_station(&client.world, system, station, ship, APPROACH_CLEARANCE)).await.expect("station phase timed out: station approach");
    let change = tokio::time::timeout(std::time::Duration::from_secs(30), dock(identity, &client.db, &client.world, Some(system), station, None::<&mut Client>)).await.expect("station phase timed out: dock").unwrap();
    client.session.apply(change.updates);
}

#[cfg(any(feature = "tests-ships", feature = "tests-combat"))]
pub(in crate::services) async fn board_call(c: &mut Client, target: i64, context: Value) -> infinity_service::call::CallResult {
    let args = [Value::Int(target), context];
    let kwargs = Value::None;
    let call = infinity_service::call::Call { request: None, service: "ship", method: "Board", args: &args, kwargs: &kwargs, bound: true, bind_params: None };
    crate::services::ship::dispatch(c, &call).await.expect("ship Board routed")
}

#[cfg(feature = "tests-combat")]
pub(in crate::services) async fn jump(client: &mut Client, from: i64, to: i64) -> CallResult {
    stargate_jump(client, from, to).await
}

#[cfg(feature = "tests-combat")]
pub(in crate::services) async fn transfer(client: &mut Client, destination: i64, pos: infinity_core::vector::V3) -> Result<(), CallError> {
    // Older combat fixtures predate the authenticated transport boundary.
    // Complete their real session and register it through production presence.
    let system = client.session.int("solarsystemid").expect("fixture system");
    client.session.apply(vec![("userid", Value::Int(client.login.user_id)),
        ("solarsystemid2", Value::Int(system))]);
    let online = infinity_core::session::OnlineSession::from_session(&client.session).expect("fixture session");
    crate::services::presence::online(&Identity::from_session(&client.session), &client.world, &client.chat,
        client.notify_tx.clone(), None, online);
    transport::relocate(client, transport::Destination::Space { system: destination, position: pos }).await
}

#[cfg(any(feature = "tests-ships", feature = "tests-combat"))]
pub(in crate::services) fn maintenance_host_type(sde: &infinity_sde::Sde) -> (i32, f64) {
    use infinity_core::consts::{CATEGORY_SHIP, dogma::ATTR_SHIP_MAINTENANCE_BAY_CAPACITY};
    let host_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && t.attribute(ATTR_SHIP_MAINTENANCE_BAY_CAPACITY).is_some_and(|v| v.is_finite() && v > 0.0)
        && super::balls::radius(sde, t.type_id).is_ok()).expect("SDE maintenance bay host");
    (host_type.type_id, host_type.attribute(ATTR_SHIP_MAINTENANCE_BAY_CAPACITY).unwrap())
}

#[cfg(any(feature = "tests-ships", feature = "tests-combat"))]
pub(in crate::services) async fn install_maintenance_host(f: &crate::services::drones::tests::fixture::Fixture, host_owner: i64, host_corp: i64, host_kind: i32, active_radius: f64) -> i64 {
    use infinity_storage::dao::items::{creation, ship_configuration::{self, Patch}, space_ships::FreeShip};
    let host_pos = [active_radius + f64::from(super::balls::radius(&f.sde, host_kind).unwrap()) + 500.0, 0.0, 0.0];
    let host = creation::positioned(&f.db, host_kind, host_owner, f.system, host_pos).await.unwrap();
    let row = FreeShip { item_id: host, type_id: host_kind, owner_id: host_owner, corporation_id: host_corp, alliance_id: -1, pos: host_pos };
    let ball = super::balls::unpiloted(&f.db, f.sde.clone(), &row).await.unwrap();
    f.world.with(f.system, move |s| ball.install(s, |s, ball| s.add_persistent_ship(ball))).await.unwrap();
    f.db.transaction(|tx, _: &mut ()| Box::pin(async move {
        assert!(infinity_storage::dao::items::ship::lock_reload_ship(tx, host).await?);
        assert!(ship_configuration::patch(tx, host, host_owner, &Patch { maintenance_corp: Some(true), ..Patch::default() }).await?);
        Ok::<_, infinity_storage::Error>(())
    }), |(), ()| async move { Ok(()) }).await.unwrap();
    host
}
