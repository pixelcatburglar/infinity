use super::*;

#[test]
fn goto_point_is_absolute_and_rejects_non_finite() {
    let mut ball = ship();
    let point = [100.0, 200.0, 300.0];
    let system = crate::space::System::new(1, std::sync::Arc::default(), 0);
    let events = crate::space::system::navigation::NavigationCommand::Point(point).apply(&mut ball, 77, &system);
    assert_eq!(ball.goto, point);
    assert!(ball.speed_fraction > 0.0);
    assert_eq!(events.iter().filter(|e| **e == event(77, "GotoPoint", vec![Value::Int(ball.id), Value::Float(point[0]), Value::Float(point[1]), Value::Float(point[2])])).count(), 1);
    let events = crate::space::system::navigation::NavigationCommand::Point([f64::NAN, 0.0, 0.0]).apply(&mut ball, 77, &system);
    assert!(events.is_empty());
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn unsupported_subject_does_not_warp_to_a_matching_ball() {
    use std::sync::Arc;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let system = -1;
    let target_id = -2;
    let world = space::World::new(db.clone(), sde.clone(), 1);
    world.system(system).await.unwrap();
    let mut vessel = ship();
    vessel.id = -3;
    vessel.mode = MODE_STOP;
    vessel.pos = [0.0; 3];
    vessel.old_pos = vessel.pos;
    vessel.vel = [0.0; 3];
    vessel.old_vel = vessel.vel;
    vessel.segment_acceleration = None;
    let mut target = vessel.clone();
    target.id = target_id;
    target.pos = [1000.0, 0.0, 0.0];
    target.old_pos = target.pos;
    let hull = vessel.id;
    world.with(system, move |s| { s.insert(vessel); s.insert(target); }).await.unwrap();
    let cfg = Arc::new(infinity_config::Config::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let _peer = tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (stream, address) = listener.accept().await.unwrap();
    let chat = crate::chat::Hub::new(&cfg.chat.domain, db.clone(), world.clone());
    let login = crate::handshake::Login { user_id: 1, user_name: "test".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
    let mut client = Client::new(infinity_wire::conn::Conn::new(stream, address), cfg, db, sde, chat, world.clone(), login);
    client.session.apply(vec![("charid", Value::Int(1)), ("shipid", Value::Int(hull)), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
    let before = world.ball(system, hull).await.unwrap();
    let args = [Value::str("epinstance"), Value::Int(target_id)];
    let call = Call { request: None, service: "beyonce", method: "CmdWarpToStuff", args: &args, kwargs: &Value::None, bound: false, bind_params: None };
    assert!(matches!(crate::services::dispatch(&mut client, &call).await, Ok(Value::None)));
    assert!(world.after(system, 1100).await);
    let after = world.ball(system, hull).await.unwrap();
    assert_eq!((after.mode, after.pos, after.goto), (before.mode, before.pos, before.goto));
    world.remove_ball(system, hull).await;
    world.remove_ball(system, target_id).await;
}

/// A stopped protected capsule keeps its receipt on the same stop command.
/// One changed warp consumes that receipt once and queues the route.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn protected_stop_keeps_the_receipt_and_one_warp_consumes_it() {
    use std::sync::Arc;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let system_id = sde.map.systems().next().expect("SDE system").solar_system_id;
    let capsule_type = sde.types.iter().find(|ty| ty.group_id == Some(infinity_core::consts::GROUP_CAPSULE)).expect("capsule type").type_id;
    let fixture = crate::services::tests::fixture::create_ship(&db, capsule_type, crate::services::tests::fixture::ShipLocation::Space { system: system_id }, &[]).await.unwrap();
    let created_at = infinity_core::time::filetime_now();
    let deadline = created_at + infinity_core::consts::RECLONER_ARRIVAL_PROTECTION;
    let arrival = infinity_storage::dao::characters::clones::ArrivalRow {
        character_id: fixture.character, capsule_id: fixture.ship, source_capsule_id: fixture.ship + 9,
        kind: infinity_storage::dao::characters::clones::ArrivalKind::Recloner { protection_until: deadline, consumed: false, action: None },
        carrier_ship_id: fixture.ship + 7, solar_system_id: system_id, x: 0.0, y: 0.0, z: 0.0, created_at,
    };
    let world = space::World::new(db.clone(), sde.clone(), 1);
    world.system(system_id).await.unwrap();
    let outcome = crate::tests::catch_scenario(async {
        world.register_pilot(fixture.character, tokio::sync::mpsc::unbounded_channel().0);
        let security = crate::services::crimewatch::security_status(&db, fixture.character).await.unwrap();
        let prepared = super::balls::piloted(&db, sde.clone(), &infinity_storage::dao::items::space_ships::FreeShip {
            item_id: fixture.ship, type_id: capsule_type, owner_id: fixture.character,
            corporation_id: 1, alliance_id: -1, pos: [0.0; 3],
        }, fixture.character, security).await.unwrap();
        world.with(system_id, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        infinity_storage::dao::characters::clones::record_arrival(&db, &arrival).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=NULL, solar_system_id=$2, ship_id=$3 WHERE character_id=$1", &[&fixture.character, &system_id, &fixture.ship]).await.unwrap();
        world.with(system_id, { let arrival = arrival.clone(); move |s| s.install_recloner_arrival(arrival) }).await.unwrap();
        let unchanged = world.with(system_id, { let ship = fixture.ship; move |s| s.navigation_admission(ship, crate::space::system::navigation::NavigationCommand::Stop) }).await.unwrap();
        assert!(matches!(unchanged, crate::space::system::navigation::NavAdmission::Unchanged));
        let identity = infinity_storage::dao::characters::clones::ArrivalIdentity { character: fixture.character, capsule: fixture.ship, source_capsule: fixture.ship + 9, created_at };
        let kept = infinity_storage::dao::characters::clones::arrival_by_identity(&db, identity).await.unwrap().unwrap();
        assert!(matches!(kept.kind, infinity_storage::dao::characters::clones::ArrivalKind::Recloner { protection_until, consumed: false, action: None } if protection_until == deadline));
        let refused = world.with(system_id, { let ship = fixture.ship; move |s| super::commit_warp(s, ship, s.projection_revision(ship), true, 1, crate::space::system::warp::WarpDestination::Exact([1_000_000.0, 0.0, 0.0]), None) }).await.unwrap();
        assert_eq!(refused.admission, super::WarpCommit::Scrambled);
        assert!(refused.completion.is_none());
        let still = infinity_storage::dao::characters::clones::arrival_by_identity(&db, identity).await.unwrap().unwrap();
        assert!(matches!(still.kind, infinity_storage::dao::characters::clones::ArrivalKind::Recloner { protection_until, consumed: false, action: None } if protection_until == deadline));
        let pending = world.with(system_id, { let ship = fixture.ship; move |s| super::commit_warp(s, ship, s.projection_revision(ship), false, 1, crate::space::system::warp::WarpDestination::Exact([1_000_000.0, 0.0, 0.0]), None) }).await.unwrap();
        assert_eq!(pending.admission, super::WarpCommit::Queued);
        let completion = pending.completion.expect("changed warp awaits the receipt");
        assert!(matches!(completion.await, Ok(Ok(crate::space::recloner::actions::Resolution::Applied))));
        let consumed = infinity_storage::dao::characters::clones::arrival_by_identity(&db, identity).await.unwrap().unwrap();
        assert!(matches!(consumed.kind, infinity_storage::dao::characters::clones::ArrivalKind::Recloner { protection_until, consumed: true, action: Some(token) } if protection_until == deadline && token > 0));
        let (ack, receipt) = tokio::sync::oneshot::channel();
        world.with(system_id, move |s| s.queue_destiny_flush(ack)).await.expect("actor");
        receipt.await.expect("scene prefix");
        let queued = world.ball(system_id, fixture.ship).await.unwrap();
        assert_eq!(queued.goto, [1_000_000.0, 0.0, 0.0]);
        assert_eq!(queued.warp.factor, 1);
    }).await;
    world.remove_ball(system_id, fixture.ship).await;
    crate::services::tests::fixture::cleanup_ship(&db, Some(&world), fixture).await.unwrap();
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
