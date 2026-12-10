//! Real ship cyno activation, resident fuel, fleet discovery and source endings.
//! Uses the shared in-space fitting and native fleet RPC fixtures; no SQL
//! corruption or synthetic running-cycle installation is used.
use super::*;
use infinity_core::consts::{FLAG_CARGO, TYPE_CAPSULE, dogma::{ATTR_CONSUMPTION_TYPE,
    ATTR_CONSUMPTION_QUANTITY, ATTR_DISALLOW_EARLY_DEACTIVATION, ATTR_DISALLOW_DOCKING,
    EFFECT_CYNO_GENERATION}};
use infinity_service::call::Call;
use infinity_wire::macho::{Address, cmd};

const EVENT: &str = "OnFleetJumpBeaconModuleChange";
const GENERATORS: [(i32, i32); 3] = [(21096, 21094), (28646, 28650), (52694, 52696)];


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn ship_cynos_publish_three_families_pay_resident_fuel_and_retire() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = nullsec_system(&sde).unwrap();
    for (index, (generator, field_type)) in GENERATORS.into_iter().enumerate() {
        let fuel = sde.types.attribute(generator, ATTR_CONSUMPTION_TYPE).expect("cyno fuel type") as i32;
        let attrs = [(ATTR_CONSUMPTION_QUANTITY, 2.0), (ATTR_DISALLOW_EARLY_DEACTIVATION, 1.0),
            (sde.dogma.effect(EFFECT_CYNO_GENERATION).unwrap().duration_attribute_id.unwrap(), 5_000.0)];
        let extra = [ShipItemSpec { type_id: fuel, flag_id: FLAG_CARGO, quantity: 10,
            singleton: false, online: false, attributes: &[] }];
        let mut source = in_space(&db, &sde, generator, EFFECT_CYNO_GENERATION, &attrs, &extra, Some(system), None).await;
        let guest = crate::services::tests::fixture::create_ship(&db, TYPE_CAPSULE,
            crate::services::tests::fixture::ShipLocation::Space { system }, &[]).await.unwrap();
        let world = source.client.world.clone();
        effects_fixture::admit(&db, &world, system, effects_fixture::ball(guest.ship, TYPE_CAPSULE, guest.character, Some(guest.character), 0.0)).await;
        let result = crate::tests::catch_scenario(async {
            let (ship, owner, module) = (source.fixture.ship, source.fixture.character, source.module);
            let fleet = crate::services::drones::tests::resources::fleet::form_fleet(&mut source.client,
                system, owner, ship, guest.character, guest.ship).await.unwrap();
            assert_eq!(source.client.session.int("fleetid"), Some(fleet));
            let (guest_tx, mut guest_rx) = tokio::sync::mpsc::unbounded_channel();
            world.register_pilot(guest.character, guest_tx);
            let (scene_tx, mut scene_rx) = tokio::sync::mpsc::unbounded_channel();
            world.observe(system, owner, ship, scene_tx).await.unwrap();
            crate::space::system::tests::events::initial_state(&mut scene_rx);
            crate::space::system::tests::events::fleet_snapshot(&mut scene_rx);
            let fuel_item = source.fixture.items[1];
            let units = effective_units(&source, module).await;
            assert!(units > 0 && units <= 10);
            let gate = world.lock_condition_snapshot(system).await.unwrap();
            let _ = drain(&mut source.rx);
            activate(&mut source, &effect_name(&sde, EFFECT_CYNO_GENERATION), module).await;
            until(&world, system, 4_000, || matches!(record(module), Record::Running)).await;
            let field = world.with(system, move |s| {
                assert!(crate::services::effects::cyno::action_blocked(s, ship, ATTR_DISALLOW_DOCKING));
                s.balls().find(|ball| ball.type_id == field_type
                    && ball.slim.iter().any(|(key, value)| *key == "sourceModuleID" && value.as_int() == Some(module)))
                    .map(|ball| (ball.id, ball.owner_id, ball.launcher, ball.char_id, ball.radius))
            }).await.unwrap().expect("real field ball");
            assert_eq!((field.1, field.2, field.3), (owner, ship, None));
            assert_eq!(f64::from(field.4), sde.types.get(field_type).unwrap().radius.unwrap());
            let events = drain(&mut guest_rx);
            assert!(events.iter().any(|(name, args)| name == EVENT && args == &vec![Value::Int(owner),
                Value::Int(system), Value::Int(field.0), Value::Int(i64::from(field_type)), Value::Bool(true)]));
            assert!(world.after(system, 1_100).await);
            world.with(system, |_| ()).await.unwrap();
            assert!(std::iter::from_fn(|| scene_rx.try_recv().ok())
                .flat_map(crate::space::system::tests::events::destiny).any(|event|
                    event.items().and_then(|stamped| stamped.get(1)).and_then(Value::items)
                        .and_then(|call| call.first()).and_then(Value::as_text).as_deref() == Some("AddBalls")),
                "field birth reaches the ordered native scene channel");
            let beacon_args = [Value::str("JumpBeacon"), Value::Int(3), Value::Int(field.0), Value::Int(i64::from(field_type))];
            let binding = Value::Int(fleet);
            let broadcast = Call { request: None, service: "fleetObjectHandler", method: "SendBroadcast",
                args: &beacon_args, kwargs: &Value::None, bound: true, bind_params: Some(&binding) };
            crate::services::fleets::dispatch(&mut source.client, &broadcast).await.unwrap().unwrap();
            assert!(drain(&mut guest_rx).iter().any(|(name, _)| name == "OnFleetBroadcast"));
            assert_eq!(quantity(&db, fuel_item).await, 10, "cycle does not write its hold immediately");
            let stored = infinity_service::items::load_items(&db, &sde,
                infinity_storage::dao::items::loading::ItemQuery::Id(fuel_item)).await.unwrap();
            let effective = crate::space::combat::cargo::effective(&world, Some(system), stored).await.unwrap();
            assert_eq!(effective[0].quantity, 10 - units);
            assert!(godma(&drain(&mut source.rx), module, i64::from(EFFECT_CYNO_GENERATION), 1) == 1);
            effects_fixture::dogma_call(&mut source.client, "Deactivate",
                &[Value::Int(module), Value::str(effect_name(&sde, EFFECT_CYNO_GENERATION))]).await.unwrap();
            assert!(world.ball(system, field.0).await.is_some(), "early stop preserves the paid field");
            if index == 1 {
                world.remove_ball(system, ship).await;
                assert!(world.ball(system, field.0).await.is_none(), "source removal retires its field synchronously");
            } else {
                until(&world, system, 7_000, || !matches!(record(module), Record::Running)).await;
                assert!(world.ball(system, field.0).await.is_none(), "cycle expiry removes field");
            }
            assert!(drain(&mut guest_rx).iter().any(|(name, args)| name == EVENT
                && args.first() == Some(&Value::Int(owner)) && args.last() == Some(&Value::Bool(false))));
            assert!(matches!(crate::services::fleets::dispatch(&mut source.client, &broadcast).await.unwrap(),
                Err(infinity_service::call::CallError::User { .. })), "expired source cannot broadcast an old beacon");
            drop(gate);
        }).await;
        crate::services::fleets::lifecycle::leave(&world, source.fixture.character);
        crate::services::fleets::lifecycle::leave(&world, guest.character);
        crate::services::tests::fixture::cleanup_ship(&db, Some(&world), guest).await.unwrap();
        teardown(&db, source).await;
        if let Err(panic) = result { std::panic::resume_unwind(panic); }
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn cyno_fleet_reconnect_replays_after_session_and_leave_never_reassigns_field() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = nullsec_system(&sde).unwrap();
    let (generator, field_type) = GENERATORS[0];
    let fuel = sde.types.attribute(generator, ATTR_CONSUMPTION_TYPE).unwrap() as i32;
    let attrs = [(ATTR_CONSUMPTION_QUANTITY, 1.0),
        (sde.dogma.effect(EFFECT_CYNO_GENERATION).unwrap().duration_attribute_id.unwrap(), 30_000.0)];
    let extra = [ShipItemSpec { type_id: fuel, flag_id: FLAG_CARGO, quantity: 10, singleton: false, online: false, attributes: &[] }];
    let mut source = in_space(&db, &sde, generator, EFFECT_CYNO_GENERATION, &attrs, &extra, Some(system), None).await;
    let world = source.client.world.clone();
    let mut guest = in_space(&db, &sde, generator, EFFECT_CYNO_GENERATION, &attrs, &[], Some(system), Some(&world)).await;
    let result = crate::tests::catch_scenario(async {
        let (owner, ship, module) = (source.fixture.character, source.fixture.ship, source.module);
        let (guest_owner, guest_ship) = (guest.fixture.character, guest.fixture.ship);
        let fleet = crate::services::drones::tests::resources::fleet::form_fleet(&mut source.client,
            system, owner, ship, guest_owner, guest_ship).await.unwrap();
        activate(&mut source, &effect_name(&sde, EFFECT_CYNO_GENERATION), module).await;
        until(&world, system, 4_000, || matches!(record(module), Record::Running)).await;
        world.with(system, |_| ()).await.unwrap();
        crate::services::fleets::lifecycle::disconnect(&world, guest_owner, source.client.session.sid);
        guest.client.session.sid += 1;
        let binding = Value::Int(fleet);
        for method in ["Reconnect", "AcceptInvite"] {
            guest.client.outbox.clear();
            crate::services::fleets::dispatch(&mut guest.client, &Call { request: None, service: "fleetObjectHandler", method,
                args: &[], kwargs: &Value::None, bound: true, bind_params: Some(&binding) }).await.unwrap().unwrap();
        }
        assert_eq!(guest.client.session.int("fleetid"), Some(fleet));
        let session = guest.client.outbox.iter().position(|packet| packet.command == cmd::SESSIONCHANGENOTIFICATION).expect("fleet session transition");
        let replay = guest.client.outbox.iter().position(|packet|
            matches!(&packet.destination, Address::Broadcast { broadcast_id, .. } if broadcast_id.as_text().as_deref() == Some(EVENT))).expect("beacon replay notification");
        assert!(session < replay, "client clears beacon maps during fleetid change");
        let _ = drain(&mut guest.rx);
        crate::services::fleets::lifecycle::leave(&world, owner);
        assert!(drain(&mut guest.rx).iter().any(|(name, args)| name == EVENT && args.last() == Some(&Value::Bool(false))));
        assert!(world.with(system, move |s| s.balls().any(|ball| ball.type_id == field_type && ball.launcher == ship)).await.unwrap(), "fleet leave does not erase the paid physical field");
        source.client.session.apply(vec![("fleetid", Value::None)]);
        let kwargs = Value::None;
        crate::services::fleets::dispatch(&mut source.client, &Call { request: None, service: "fleetObjectHandler", method: "CreateFleet", args: &[], kwargs: &kwargs, bound: false, bind_params: None }).await.unwrap().unwrap();
        let next = source.client.bound.values().filter_map(|(service, params)| (service == "fleetObjectHandler").then(|| params.as_int()).flatten()).max().unwrap();
        source.client.outbox.clear();
        crate::services::fleets::dispatch(&mut source.client, &Call { request: None, service: "fleetObjectHandler", method: "Init",
            args: &[], kwargs: &Value::None, bound: true, bind_params: Some(&Value::Int(next)) }).await.unwrap().unwrap();
        assert!(!source.client.outbox.iter().any(|packet| matches!(&packet.destination,
            Address::Broadcast { broadcast_id, .. } if broadcast_id.as_text().as_deref() == Some(EVENT))), "old field is not transferred to a new fleet");
        world.remove_ball(system, ship).await;
        assert!(!world.with(system, move |s| s.balls().any(|ball| ball.type_id == field_type && ball.launcher == ship)).await.unwrap());
    }).await;
    crate::services::fleets::lifecycle::leave(&world, source.fixture.character);
    crate::services::fleets::lifecycle::leave(&world, guest.fixture.character);
    teardown(&db, guest).await;
    teardown(&db, source).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn cyno_speed_highsec_and_short_fuel_refuse_without_field_or_item_loss() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    for refusal in ["speed", "highsec", "fuel"] {
        let system = if refusal == "highsec" {
            sde.map.systems().find(|system| infinity_service::security::highsec_system(&sde, system.solar_system_id)
                && sde.map.celestials(system.solar_system_id).any(|c| c.x.is_some() && c.y.is_some() && c.z.is_some())).unwrap().solar_system_id
        } else { nullsec_system(&sde).unwrap() };
        let generator = GENERATORS[0].0;
        let fuel = sde.types.attribute(generator, ATTR_CONSUMPTION_TYPE).unwrap() as i32;
        let attrs = [(ATTR_CONSUMPTION_QUANTITY, if refusal == "fuel" { 20.0 } else { 2.0 })];
        let extra = [ShipItemSpec { type_id: fuel, flag_id: FLAG_CARGO,
            quantity: if refusal == "fuel" { 1 } else { 10 }, singleton: false, online: false, attributes: &[] }];
        let mut source = in_space(&db, &sde, generator, EFFECT_CYNO_GENERATION, &attrs, &extra, Some(system), None).await;
        let result = crate::tests::catch_scenario(async {
            let (ship, module) = (source.fixture.ship, source.module);
            if refusal == "speed" {
                let owner = source.fixture.character;
                let world = source.client.world.clone();
                let ball = world.ball(system, ship).await.unwrap();
                let row = infinity_storage::dao::items::space_ships::FreeShip {
                    item_id: ship, type_id: ball.type_id, owner_id: owner,
                    corporation_id: ball.corp_id, alliance_id: ball.alliance_id, pos: ball.pos,
                };
                let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, owner, 0.0).await.unwrap();
                assert!(prepared.ball.free);
                world.with(system, move |s| {
                    s.remove_ball(ship);
                    prepared.install(s, |s, ball| s.add_ship(ball));
                }).await.unwrap();
                effects_fixture::gm_value(&mut source.client, ship, infinity_core::consts::dogma::ATTR_MAX_VELOCITY, 1_000.0).await;
                effects_fixture::gm_value(&mut source.client, ship, infinity_core::consts::dogma::ATTR_AGILITY, 0.001).await;
                source.client.login.role = 0;
                crate::services::ship::dispatch(&mut source.client, &Call { request: None, service: "beyonce", method: "CmdGotoDirection",
                    args: &[Value::Float(1.0), Value::Float(0.0), Value::Float(0.0)], kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap().unwrap();
                assert!(source.client.world.after(system, 2_100).await);
                assert!(source.client.world.with(system, move |s| {
                    let velocity = s.ball(ship).unwrap().state_at(s.now_ms()).1;
                    crate::space::dot(velocity, velocity).sqrt() > 500.0
                }).await.unwrap());
            }
            let before = quantity(&db, source.fixture.items[1]).await;
            if refusal == "fuel" { assert!(effective_units(&source, module).await > before); }
            let activate_args = activate_args(&source, &effect_name(&sde, EFFECT_CYNO_GENERATION));
            let activation = effects_fixture::dogma_call(&mut source.client, "Activate", &activate_args).await;
            if refusal == "fuel" {
                activation.unwrap();
                until(&source.client.world, system, 4_000, || !matches!(record(module), Record::Pending)).await;
            } else { assert!(matches!(activation, Err(infinity_service::call::CallError::User { .. }))); }
            assert!(!source.client.world.with(system, move |s| s.balls().any(|ball| GENERATORS.iter().any(|(_, field)| *field == ball.type_id) && ball.launcher == ship)).await.unwrap());
            assert_eq!(quantity(&db, source.fixture.items[1]).await, before);
            assert_eq!(godma(&drain(&mut source.rx), module, i64::from(EFFECT_CYNO_GENERATION), 1), 0);
        }).await;
        teardown(&db, source).await;
        if let Err(panic) = result { std::panic::resume_unwind(panic); }
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and published content; run this exact test serially"]
async fn mobile_inhibitor_blocks_ordinary_and_industrial_but_allows_covert_fields() {
    use infinity_sde::space_components::cyno::TYPE_MOBILE_CYNOSURAL_INHIBITOR;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = nullsec_system(&sde).unwrap();
    let mut sources = Vec::new();
    for (generator, _) in GENERATORS {
        let fuel = sde.types.attribute(generator, ATTR_CONSUMPTION_TYPE).unwrap() as i32;
        let attrs = [(ATTR_CONSUMPTION_QUANTITY, 1.0),
            (sde.dogma.effect(EFFECT_CYNO_GENERATION).unwrap().duration_attribute_id.unwrap(), 5_000.0)];
        let extra = [
            ShipItemSpec { type_id: fuel, flag_id: FLAG_CARGO, quantity: 10, singleton: false, online: false, attributes: &[] },
            ShipItemSpec { type_id: TYPE_MOBILE_CYNOSURAL_INHIBITOR, flag_id: FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] },
        ];
        let shared_world = sources.first().map(|source: &InSpace| &source.client.world);
        let source = in_space(&db, &sde, generator, EFFECT_CYNO_GENERATION, &attrs, &extra,
            Some(system), shared_world).await;
        sources.push(source);
    }
    let world = sources[0].client.world.clone();
    let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    crate::services::tests::fixture::start_content_host(&config, &db, &sde, &world).await;
    let result = crate::tests::catch_scenario(async {
        let (ship, owner) = (sources[0].fixture.ship, sources[0].fixture.character);
        let required = infinity_social::skills::requirements::requirements(&sde, TYPE_MOBILE_CYNOSURAL_INHIBITOR).collect();
        crate::services::skills::gm::apply(&mut sources[0].client, owner,
            infinity_social::skills::gm::Change::Set(required)).await.unwrap();
        crate::services::tests::fixture::park_clear_for_depot(&world, &sde, system, ship).await;
        let position = world.with(system, move |s| s.sample_position(ship).unwrap()).await.unwrap();
        for source in &sources[1..] {
            let other = source.fixture.ship;
            world.with(system, move |s| s.command(other, move |ball, _, _| { ball.pos = position; Vec::new() })).await.unwrap();
        }
        assert!(world.after(system, 1_100).await);
        let source = sources[0].fixture.items[2];
        let inhibitor = crate::services::tests::fixture::native_drop_item(&mut sources[0].client, system, source).await;
        tokio::time::timeout(std::time::Duration::from_secs(80), async {
            while !world.with(system, move |s| s.cyno_suppressed(ship)).await.unwrap() {
                assert!(world.after(system, 1_000).await);
            }
        }).await.expect("real component activation");
        for (index, source) in sources.iter_mut().enumerate() {
            let module = source.module;
            let args = activate_args(source, &effect_name(&sde, EFFECT_CYNO_GENERATION));
            let activated = effects_fixture::dogma_call(&mut source.client, "Activate", &args).await;
            if index == 1 {
                activated.unwrap();
                until(&world, system, 4_000, || matches!(record(module), Record::Running)).await;
            } else {
                assert!(matches!(activated, Err(infinity_service::call::CallError::User { .. })));
                assert_eq!(quantity(&db, source.fixture.items[1]).await, 10);
            }
        }
        let facts = world.with(system, move |s| {
            let kind = s.ball(ship).unwrap().type_id;
            s.prepare_combat_source(ship, None, None, Some(kind), infinity_service::facts::FactOrigin::Natural,
                crate::space::targeting::next_generation(), 1, 1, |_| true)
        }).await.unwrap().unwrap();
        crate::services::combat::damage::apply_damage_guarded(&db, &world, system, inhibitor, [1.0e12; 4],
            crate::services::combat::damage::DamageSource { facts: Some(facts), ..Default::default() }, false, |_| true).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while world.ball(system, inhibitor).await.is_some() { tokio::task::yield_now().await; }
        }).await.unwrap();
        assert!(!world.with(system, move |s| s.cyno_suppressed(ship)).await.unwrap());
    }).await;
    for source in sources.into_iter().rev() { teardown(&db, source).await; }
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
