use super::*;
use super::super as panic;
async fn dock_fixture(scene: &mut panic::fixture::Scene, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, effect: i32, attrs: &[(i32, f64)]) -> (usize, Receiver, i64, f64) {
    use infinity_core::consts::dogma::ATTR_DISALLOW_DOCKING;
    let source_index = panic::adopt_source(scene, db, sde, effect, attrs).await;
    let world = scene.world().expect("source world");
    let system = scene.system().expect("source system");
    let station = sde.map.stations().find(|row| row.solar_system_id == Some(system)
        && row.constellation_id.is_some() && row.region_id.is_some()
        && sde.map.celestial(row.station_id).is_some_and(|body| body.x.is_some() && body.y.is_some() && body.z.is_some()))
        .expect("real station in source system").station_id;
    let station_ball = world.ball(system, station).await.expect("loaded station ball");
    let mut station_near = station_ball.pos;
    station_near[0] += f64::from(station_ball.radius) + 1.0;
    let source_ship = scene.at(source_index).fixture.ship;
    panic::place_at(&world, system, source_ship, station_near).await;
    panic::fit_lock(scene.at(source_index), db).await;
    let center = panic::field_center(scene.at(source_index)).await;
    let rock = *panic::grow(scene, db, source_ship, center, crate::space::asteroids::Field::Ore).await.first().expect("source ore");
    panic::prove_rock(scene.at(source_index), sde, rock).await;
    panic::lock_rock(scene.at(source_index), db, rock).await;
    panic::place_at(&world, system, source_ship, station_near).await;
    let source_owner = scene.at(source_index).fixture.character;
    assert!(crate::services::combat::targeting_charges::targets_of(source_owner).contains(&rock), "source retains its real ore lock");
    let drone_type = ordinary_drone(sde, 650).expect("ordinary turret drone fitting receiver bay and bandwidth");
    let receiver = receiver_hull(scene, source_index, db, sde, 650, drone_type, None, &[], false).await;
    let ship = receiver.ship;
    let owner = receiver.owner;
    let source = scene.at(source_index);
    crate::services::drones::tests::resources::fleet::form_fleet(&mut source.client, source.system, source.fixture.character, source.fixture.ship, owner, ship).await.expect("receiver fleet");
    let (identity_current, gap, entosis, mode, baseline) = world.with(system, move |actor| {
        let pilot = actor.pilot_ball(owner).is_some_and(|ball| ball.id == ship);
        let (hull, dock) = actor.ball(ship).zip(actor.ball(station)).expect("hull and station");
        let gap = crate::space::dist(hull.position_at(actor.now_ms()), dock.position_at(actor.now_ms()))
            - f64::from(hull.radius) - f64::from(dock.radius);
        let entosis = crate::space::sovereignty::links::blocks(actor, ship);
        let mode = crate::services::effects::active_cycle::mode_locked(actor, ship);
        let value = actor.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, ATTR_DISALLOW_DOCKING)).expect("receiver fit");
        (pilot, gap, entosis, mode, value)
    }).await.expect("actor");
    assert!(identity_current && gap <= 1.0 && !entosis && !mode && baseline <= 0.0, "valid station, owner, distance and baseline restriction");
    assert!(crate::services::crimewatch::weapons_timer(owner).is_none(), "passive receiver has no weapons timer");
    assert_eq!(receiver.client.session.int("charid"), Some(owner));
    assert_eq!(receiver.client.session.int("shipid"), Some(ship));
    assert_eq!(receiver.client.session.int("solarsystemid"), Some(system));
    assert!(receiver.client.session.int("stationid").is_none());
    (source_index, receiver, station, baseline)
}

pub(super) async fn dock_consumer(scene: &mut panic::fixture::Scene, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, effect: i32, attrs: &[(i32, f64)]) {
    use infinity_dogma::{runtime::RuntimeReceiverKey};
    use infinity_core::consts::dogma::ATTR_DISALLOW_DOCKING;
    let (source_index, mut receiver, station, baseline) = dock_fixture(scene, db, sde, effect, attrs).await;
    let (world, system, ship, owner) = (receiver.client.world.clone(), receiver.system, receiver.ship, receiver.owner);
    panic::accepted(scene.at(source_index), db, effect, "dock source").await;
    let (landed, blocked, still_legal) = world.with(system, move |actor| {
        let (hull, dock) = actor.ball(ship).zip(actor.ball(station)).expect("hull and station");
        let gap = crate::space::dist(hull.position_at(actor.now_ms()), dock.position_at(actor.now_ms()))
            - f64::from(hull.radius) - f64::from(dock.radius);
        let still_legal = actor.pilot_ball(owner).is_some_and(|ball| ball.id == ship) && gap <= 1.0
            && !crate::space::sovereignty::links::blocks(actor, ship)
            && !crate::services::effects::active_cycle::mode_locked(actor, ship);
        let landed = actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 6 && value == 1.0);
        let blocked = actor.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, ATTR_DISALLOW_DOCKING)).expect("receiver fit");
        (landed, blocked, still_legal)
    }).await.expect("actor");
    assert!(landed && blocked > 0.0 && still_legal, "PANIC is the live restriction on an otherwise legal dock");
    assert!(crate::services::crimewatch::weapons_timer(owner).is_none(), "no weapons timer at dock admission");
    let args = [Value::Int(station)];
    let kwargs = Value::None;
    let call = Call { request: None, service: "beyonce", method: "CmdDock", args: &args, kwargs: &kwargs, bound: true, bind_params: None };
    let refusal = crate::services::ship::dispatch(&mut receiver.client, &call).await.expect("beyonce dispatch");
    assert!(matches!(refusal, Err(infinity_service::call::CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_DOCKING_REQUEST_DENIED), "live PANIC refuses the legal dock");
    assert_eq!(receiver.client.session.int("solarsystemid"), Some(system));
    assert!(receiver.client.session.int("stationid").is_none());
    assert!(world.ball(system, ship).await.is_some(), "refused dock keeps receiver in space");
    for _ in 0..1000 {
        if world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).is_empty()).await.expect("actor") { break; }
        assert!(world.after(system, 100).await, "actor stopped before PANIC expiry");
    }
    let (expired, restored) = world.with(system, move |actor| (
        actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).is_empty(),
        actor.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, ATTR_DISALLOW_DOCKING)).expect("receiver fit"),
    )).await.expect("actor");
    assert!(expired && restored == baseline, "natural expiry restores docking authority");
    assert!(crate::services::crimewatch::weapons_timer(owner).is_none(), "passive receiver still has no weapons timer");
    assert_eq!(crate::services::ship::dispatch(&mut receiver.client, &call).await.expect("beyonce dispatch").expect("dock after expiry"), Value::None);
    assert_eq!(receiver.client.session.int("stationid"), Some(station));
    assert!(receiver.client.session.int("solarsystemid").is_none());
    assert_eq!(receiver.client.session.int("shipid"), Some(ship));
    let location = infinity_storage::dao::characters::ship::current(db, owner).await.expect("character location").expect("character");
    assert_eq!((location.station, location.system, location.ship), (Some(station), Some(system), Some(ship)), "durable docked character");
    let items = infinity_storage::dao::items::loading::load_items(db, infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.expect("docked ship");
    assert!(matches!(items.as_slice(), [item] if item.owner_id == owner && item.location_id == station), "durable docked ship ownership");
    assert!(world.ball(system, ship).await.is_none(), "docked hull leaves the actor");
    assert!(world.with(system, move |actor| actor.pilot_ball(owner).is_none()).await.expect("actor"), "docked pilot leaves the actor");
}

pub(super) async fn dock_commit_consumer(scene: &mut panic::fixture::Scene, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, effect: i32, attrs: &[(i32, f64)]) {
    use infinity_dogma::{runtime::RuntimeReceiverKey};
    use infinity_core::consts::dogma::ATTR_DISALLOW_DOCKING;
    let (source_index, receiver, station, baseline) = dock_fixture(scene, db, sde, effect, attrs).await;
    let (world, system, ship, owner) = (receiver.client.world.clone(), receiver.system, receiver.ship, receiver.owner);
    let identity = infinity_service::identity::Identity::from_session(&receiver.client.session);
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let (admitted_tx, admitted_rx) = tokio::sync::oneshot::channel();
    let dock = async {
        let mut observer = crate::services::tests::fixture::DockBarrier {
            world: world.clone(), client: owner, accepted: Some(accepted_tx), admitted: Some(admitted_rx),
            admission_error: "PANIC admission barrier closed",
        };
        crate::services::ship::dock(&identity, db, &world, Some(system), station, Some(&mut observer)).await
    };
    let producer = async {
        let accepted = tokio::time::timeout(std::time::Duration::from_secs(30), accepted_rx).await.expect("dock acceptance deadline").expect("dock accepted");
        assert_eq!(accepted, station, "original legal dock reached admission");
        panic::accepted(scene.at(source_index), db, effect, "dock race source").await;
        let (landed, blocked, legal) = world.with(system, move |actor| {
            let (hull, dock) = actor.ball(ship).zip(actor.ball(station)).expect("hull and station");
            let gap = crate::space::dist(hull.position_at(actor.now_ms()), dock.position_at(actor.now_ms()))
                - f64::from(hull.radius) - f64::from(dock.radius);
            let legal = actor.pilot_ball(owner).is_some_and(|ball| ball.id == ship) && gap <= 1.0
                && !crate::space::sovereignty::links::blocks(actor, ship)
                && !crate::services::effects::active_cycle::mode_locked(actor, ship);
            let landed = actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 6 && value == 1.0);
            let blocked = actor.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, ATTR_DISALLOW_DOCKING)).expect("receiver fit");
            (landed, blocked, legal)
        }).await.expect("actor");
        assert!(baseline <= 0.0 && landed && blocked > 0.0 && legal, "PANIC lands after admission on the otherwise legal receiver");
        assert!(crate::services::crimewatch::weapons_timer(owner).is_none(), "no weapons timer in dock race");
        admitted_tx.send(()).expect("release dock barrier");
    };
    let (result, ()) = tokio::join!(dock, producer);
    assert!(matches!(result, Err(infinity_service::call::CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_DOCKING_REQUEST_DENIED), "final dock commit refuses PANIC");
    let (landed, blocked, live) = world.with(system, move |actor| {
        let landed = actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 6 && value == 1.0);
        let blocked = actor.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, ATTR_DISALLOW_DOCKING)).expect("receiver fit");
        let live = actor.pilot_ball(owner).is_some_and(|ball| ball.id == ship)
            && actor.combat_phase(ship) == Some(crate::space::combat::CombatPhase::Live);
        (landed, blocked, live)
    }).await.expect("actor");
    assert!(landed && blocked > 0.0 && live, "final refusal leaves live PANIC receiver in space");
    assert_eq!(receiver.client.session.int("charid"), Some(owner));
    assert_eq!(receiver.client.session.int("shipid"), Some(ship));
    assert_eq!(receiver.client.session.int("solarsystemid"), Some(system));
    assert!(receiver.client.session.int("stationid").is_none());
    let location = infinity_storage::dao::characters::ship::current(db, owner).await.expect("character location").expect("character");
    assert_eq!((location.station, location.system, location.ship), (None, Some(system), Some(ship)), "final refusal preserves durable character location");
    let items = infinity_storage::dao::items::loading::load_items(db, infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.expect("ship item");
    assert!(matches!(items.as_slice(), [item] if item.owner_id == owner && item.location_id == system), "final refusal preserves durable ship ownership");
}
