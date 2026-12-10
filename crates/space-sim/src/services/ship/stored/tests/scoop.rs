//! Bound maintenance-bay recovery, relaunch and waiter cancellation using the
//! existing real database and actor fixture. No live-client rendering is covered.
use super::*;
use infinity_core::consts::{FLAG_FITTING_FIRST, MAX_CARGO_CONTAINER_TRANSFER_DISTANCE};
use infinity_storage::dao::items::{charges, combat, inventory, ship_appearance};

/// Choose and place on a clear side of the carrier in one guarded command.
async fn place_near_carrier(b: &BayFixture, target: i64) {
    let (host, system) = (b.host, b.f.system);
    let (sent, received) = tokio::sync::oneshot::channel();
    b.f.world.with(system, move |s| s.command(target, move |ball, _, s| {
        let host = s.sampled_ball(host).expect("carrier exists during near placement");
        let offset = f64::from(host.radius) + f64::from(ball.radius)
            + crate::services::ship::transition_fixture::APPROACH_CLEARANCE;
        let point = crate::services::ship::transition_fixture::approach_candidates(host.pos, offset)
            .find(|&point| crate::services::ship::transition_fixture::pose_clear(s, &[target], f64::from(ball.radius), point));
        if let Some(point) = point {
            ball.pos = point;
            ball.vel = [0.0; 3];
            ball.stop();
        }
        let _ = sent.send(point);
        Vec::new()
    })).await.expect("system actor during near placement");
    received.await.expect("near-placement command callback completed")
        .expect("collision-clear maintenance position");
    assert!(surface_gap(b, host, target).await <= MAX_CARGO_CONTAINER_TRANSFER_DISTANCE);
}

/// Use real Eject and Board, not a synthetic carrier pilot/session. The capsule
/// between them also supplies the no-maintenance-bay refusal when requested.
async fn carrier(b: &mut BayFixture, reject_without_bay: bool) -> (i64, i64) {
    let (target, host, owner, system) = (b.f.ship, b.host, b.f.owner, b.f.system);
    let host_row = infinity_service::items::load_items(&b.f.db, &b.f.sde, ItemQuery::Id(host)).await.unwrap().pop().unwrap();
    assert!(inventory::move_item(&b.f.db, &host_row, system, 0, owner, true).await.unwrap());
    let mut ball = b.f.world.ball(system, host).await.unwrap();
    assert!(infinity_storage::dao::items::boarding::position_moved(&b.f.db, host, owner, system, ball.pos).await.unwrap());
    ball.owner_id = owner;
    replace_ball_preserving_condition(b, ball).await;
    let levels = infinity_social::skills::requirements::requirements(&b.f.sde, host_row.type_id)
        .filter(|&(_, level)| level > 0).collect();
    crate::services::skills::gm::apply(&mut b.f.client, owner, infinity_social::skills::gm::Change::Set(levels)).await.unwrap();
    state(b.call("Eject", &[]).await.unwrap());
    let capsule = b.f.client.session.int("shipid").unwrap();
    if reject_without_bay {
        assert!(b.f.sde.types.get(TYPE_CAPSULE).unwrap().attribute(ATTR_SHIP_MAINTENANCE_BAY_CAPACITY).unwrap_or(0.0) <= 0.0);
        assert!(b.call("ScoopToSMA", &[Value::Int(target)]).await.is_err());
    }
    crate::space::session_change::test_support::wait_for_ship_change().await;
    state(b.call("Board", &[Value::Int(host), Value::Int(capsule)]).await.unwrap());
    b.f.ship = host;
    place_near_carrier(b, target).await;
    selected(b, host).await;
    (target, capsule)
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn scoop_and_relaunch_preserve_hull_contents_and_carrier_session() {
    let mut b = BayFixture::new().await;
    let result = catch_scenario(Box::pin(async {
        let (target, owner, host) = (b.f.ship, b.f.owner, b.host);
        let content = cargo(&b, target, owner).await;
        let (module_type, charge_type) = crate::services::combat::targeting_charges::tests::compatible_ammunition(&b.f.sde);
        let module = creation::rookie_ship(&b.f.db, module_type, owner, target, FLAG_FITTING_FIRST).await.unwrap();
        assert!(combat::apply_loads(&b.f.db, target, &[(module, FLAG_FITTING_FIRST, charge_type, 3, 0, None)]).await.unwrap());
        infinity_storage::dao::items::ship_assembly::begin_new(&b.f.db, &[target]).await.unwrap();
        assert!(inventory::rename(&b.f.db, target, "Recovered hull", owner, b.kind, b.f.system, 0, 64).await.unwrap());
        let fit = crate::services::fit::Fit::load(&b.f.db, b.f.sde.clone(), owner, target).await.unwrap();
        let condition = crate::services::combat::prepare_condition_with_fit(&b.f.db, target, &fit.dogma).await.unwrap().into_condition();
        b.f.world.with(b.f.system, move |s| s.install_condition(target, condition, fit)).await.unwrap();
        let (recovered, _) = carrier(&mut b, false).await;
        assert_eq!(recovered, target);
        let appearance = ship_appearance::load(&b.f.db, target).await.unwrap().unwrap();
        let session: Vec<_> = b.f.client.session.attributes().map(|(k, v)| (k.to_owned(), v.clone())).collect();
        let damage = active_armor_hull(&b, target).await.unwrap();
        assert!(ship_configuration::patch(&b.f.db, target, owner, &Patch { maintenance_fleet: Some(true), ..Patch::default() }).await.unwrap());
        let configuration = ship_configuration::get(&b.f.db, target).await.unwrap().unwrap();
        let online = b.f.world.online_session(owner);
        let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        b.f.client.notify_tx = tx.clone();
        crate::space::session_change::test_support::register_elapsed(&b.f.world, owner, tx);
        b.f.world.set_online_session(owner, online.clone());
        let db = b.f.db.clone();
        assert_eq!(character_before_items(&db, owner, &[target, host], async {
            b.call("ScoopToSMA", &[Value::Int(target)]).await.unwrap()
        }).await, Value::None);
        let stored = row(&b, target).await;
        assert_eq!((stored.owner_id, stored.location_id, stored.flag_id, stored.quantity, stored.singleton),
            (owner, host, FLAG_SHIP_HANGAR, 1, true));
        let item = infinity_service::items::enrich_item(&b.f.sde, stored).unwrap();
        let expected = vec![infinity_service::items::item_row(&item),
            infinity_service::items::item_change_dict([(infinity_core::consts::IX_LOCATION_ID, Value::Int(b.f.system)),
                (infinity_core::consts::IX_FLAG, Value::Int(0))]), Value::None];
        assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(event, args)| event == "OnItemChange" && args == expected),
            "ScoopToSMA must deliver the committed hull movement to its owner");
        assert!(b.f.world.ball(b.f.system, target).await.is_none());
        assert_cargo(&b, content, target, owner).await;
        let fitted = row(&b, module).await;
        assert_eq!((fitted.owner_id, fitted.location_id, fitted.flag_id), (owner, target, FLAG_FITTING_FIRST));
        let loaded = charges::loaded(&b.f.db, target, FLAG_FITTING_FIRST).await.unwrap().unwrap();
        assert_eq!((loaded.type_id, loaded.quantity), (charge_type, 3));
        let stored_appearance = ship_appearance::load(&b.f.db, target).await.unwrap().unwrap();
        assert_eq!((&stored_appearance.name, stored_appearance.assembly, stored_appearance.dirt_timestamp, stored_appearance.player_kills),
            (&appearance.name, appearance.assembly, appearance.dirt_timestamp, appearance.player_kills));
        assert!(b.call("ScoopToSMA", &[Value::Int(target)]).await.is_err());
        assert_eq!(b.call("LaunchFromContainer", &[Value::Int(host), Value::Int(target)]).await.unwrap(), Value::None);
        assert_eq!(active_armor_hull(&b, target).await, Some(damage));
        assert_cargo(&b, content, target, owner).await;
        assert_eq!(row(&b, module).await.location_id, target);
        assert_eq!(charges::loaded(&b.f.db, target, FLAG_FITTING_FIRST).await.unwrap().unwrap().quantity, 3);
        let kept_configuration = ship_configuration::get(&b.f.db, target).await.unwrap().unwrap();
        assert_eq!((kept_configuration.owner_id, kept_configuration.fleet_hangar_fleet, kept_configuration.fleet_hangar_corp,
            kept_configuration.maintenance_fleet, kept_configuration.maintenance_corp),
            (configuration.owner_id, configuration.fleet_hangar_fleet, configuration.fleet_hangar_corp,
                configuration.maintenance_fleet, configuration.maintenance_corp));
        assert_eq!((row(&b, target).await.location_id, row(&b, target).await.flag_id), (b.f.system, 0));
        assert_eq!(b.f.world.with(b.f.system, move |s| s.balls().filter(|ball| ball.id == target).count()).await, Some(1));
        assert_eq!(session, b.f.client.session.attributes().map(|(k, v)| (k.to_owned(), v.clone())).collect::<Vec<_>>());
        assert_eq!(b.f.world.online_session(owner), online);
        selected(&b, host).await;
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn scoop_refuses_piloted_foreign_distant_and_over_capacity_hulls() {
    let mut b = BayFixture::new().await;
    let result = catch_scenario(Box::pin(async {
        let (target, capsule) = carrier(&mut b, true).await;
        let (host, owner, system) = (b.host, b.f.owner, b.f.system);
        let content = cargo(&b, target, owner).await;
        b.capture_refusals().await;
        for id in [host, capsule] { b.refuse("ScoopToSMA", &[Value::Int(id)], None).await; }
        infinity_storage::dao::characters::selection::set_ship(&b.f.db, b.host_owner, target).await.unwrap();
        b.refuse("ScoopToSMA", &[Value::Int(target)], None).await;
        infinity_storage::dao::characters::selection::set_ship(&b.f.db, b.host_owner, b.host_pilot).await.unwrap();
        let original = infinity_service::items::load_items(&b.f.db, &b.f.sde, ItemQuery::Id(target)).await.unwrap().pop().unwrap();
        assert!(inventory::move_item(&b.f.db, &original, system, 0, b.host_owner, true).await.unwrap());
        let mut foreign = b.f.world.ball(system, target).await.unwrap();
        foreign.owner_id = b.host_owner;
        replace_ball_preserving_condition(&b, foreign).await;
        b.refuse("ScoopToSMA", &[Value::Int(target)], None).await;
        let foreign = infinity_service::items::load_items(&b.f.db, &b.f.sde, ItemQuery::Id(target)).await.unwrap().pop().unwrap();
        assert!(inventory::move_item(&b.f.db, &foreign, system, 0, owner, true).await.unwrap());
        let mut own = b.f.world.ball(system, target).await.unwrap();
        assert!(infinity_storage::dao::items::boarding::position_moved(&b.f.db, target, owner, system, own.pos).await.unwrap());
        own.owner_id = owner;
        replace_ball_preserving_condition(&b, own).await;
        let far = b.f.world.with(system, move |s| {
            let ball = s.sampled_ball(host).unwrap();
            [ball.pos[0], ball.pos[1] + f64::from(ball.radius) + f64::from(s.ball(target).unwrap().radius)
                + MAX_CARGO_CONTAINER_TRANSFER_DISTANCE + 1.0, ball.pos[2]]
        }).await.unwrap();
        assert!(crate::services::ship::transition_fixture::place_stopped(&b.f.world, system, target, far).await);
        assert!(surface_gap(&b, host, target).await > MAX_CARGO_CONTAINER_TRANSFER_DISTANCE);
        b.refuse("ScoopToSMA", &[Value::Int(target)], None).await;
        place_near_carrier(&b, target).await;
        let volume = b.f.sde.types.get(b.kind).unwrap().volume.unwrap();
        b.f.set(host, ATTR_SHIP_MAINTENANCE_BAY_CAPACITY, volume / 2.0).await;
        b.refuse("ScoopToSMA", &[Value::Int(target)], None).await;
        assert_cargo(&b, content, target, owner).await;
        assert_eq!((row(&b, target).await.location_id, row(&b, target).await.flag_id), (system, 0));
        assert!(b.f.world.ball(system, target).await.is_some());
        selected(&b, host).await;
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn cancelled_scoop_waiter_and_lost_commit_result_settle_once() {
    let mut b = BayFixture::new().await;
    let result = catch_scenario(Box::pin(async {
        let (target, _) = carrier(&mut b, false).await;
        let (system, host, owner) = (b.f.system, b.host, b.f.owner);
        let damage = b.f.world.with(system, move |s| {
            assert!(s.set_condition_fraction_mask(target, 0b010, 0.5));
            let snapshot = s.combat_condition_snapshot(target).unwrap();
            let condition = snapshot.single().expect("ordinary stored hull");
            condition.stats.max[1] - condition.now[1]
        }).await.unwrap();
        let (scene, mut deliveries) = tokio::sync::mpsc::unbounded_channel();
        b.f.world.observe(system, b.f.client.login.client_id, host, scene).await.unwrap();
        while deliveries.try_recv().is_ok() {}
        let (controlled, control) = b.f.db.with_commit_result_control();
        b.f.client.db = controlled;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut gate = control.arm_next_commit(deadline).unwrap();
        {
            let params = Value::tuple([Value::Int(system), Value::Int(GROUP_SOLAR_SYSTEM)]);
            let args = [Value::Int(target)];
            let kwargs = Value::None;
            let call = Call { request: None, service: "ship", method: "ScoopToSMA", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
            let request = crate::services::dispatch(&mut b.f.client, &call);
            tokio::pin!(request);
            tokio::select! {
                result = &mut request => panic!("scoop returned before commit gate: {result:?}"),
                result = gate.committed() => result.unwrap(),
            }
            // Dropping only this waiter must not cancel the actor-owned worker.
        }
        assert_eq!((row(&b, target).await.location_id, row(&b, target).await.flag_id), (host, FLAG_SHIP_HANGAR));
        {
            let params = Value::tuple([Value::Int(system), Value::Int(GROUP_SOLAR_SYSTEM)]);
            let args = [Value::Int(target)];
            let kwargs = Value::None;
            let call = Call { request: None, service: "ship", method: "ScoopToSMA", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
            let competing = crate::services::dispatch(&mut b.f.client, &call);
            let release_and_retire = async {
                gate.lose_result().await.unwrap();
                // Wait for the real scene removal, not a timer or a DB-location poll.
                tokio::time::timeout_at(deadline, async {
                    loop {
                        let delivery = deliveries.recv().await.expect("scene channel remains open");
                        let crate::space::SceneDelivery::Destiny(events) = delivery else { continue };
                        if events.events().iter().any(|event| {
                            let Some(call) = event.items().and_then(|v| v.get(1)).and_then(Value::items) else { return false };
                            matches!(call.first(), Some(Value::Bytes(name)) if name == b"RemoveBalls")
                                && call.get(1).and_then(Value::items).and_then(|args| args.first()).and_then(Value::items)
                                    .is_some_and(|ids| ids.iter().any(|id| id.as_int() == Some(target)))
                        }) { break; }
                    }
                }).await.expect("pending scoop retirement");
            };
            let (competing, ()) = tokio::join!(biased; competing, release_and_retire);
            assert!(competing.is_err(), "competing scoop must not move the committed hull twice");
        }
        assert!(b.f.world.ball(system, target).await.is_none());
        let saved = infinity_storage::dao::items::dogma::overrides(&b.f.db, target).await.unwrap();
        assert!(saved.iter().any(|a| a.attribute_id == infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE && (a.value - damage).abs() < 1e-9));
        assert!(!infinity_storage::dao::items::space_ships::unpiloted(&b.f.db, system).await.unwrap().iter().any(|ship| ship.item_id == target));
        selected(&b, host).await;
        // Relaunch also proves that cancellation did not leave a permanent hold.
        assert_eq!(b.call("LaunchFromContainer", &[Value::Int(host), Value::Int(target)]).await.unwrap(), Value::None);
        assert_eq!(b.call("ScoopToSMA", &[Value::Int(target)]).await.unwrap(), Value::None);
        assert_eq!(row(&b, target).await.owner_id, owner);
        let restored = crate::space::World::new(b.f.db.clone(), b.f.sde.clone(), 1);
        restored.system(system).await.unwrap();
        assert!(restored.ball(system, target).await.is_none(), "stored hull must not cold-load into space");
        assert_eq!((row(&b, target).await.location_id, row(&b, target).await.flag_id), (host, FLAG_SHIP_HANGAR));
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
