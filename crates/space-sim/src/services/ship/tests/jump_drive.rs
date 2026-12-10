//! Real fleet-cyno commands, atomic travel assets and character timer visibility.
use super::*;
use crate::services::{effects::tests::fixture as effects_fixture, tests::fixture::{self, ShipItemSpec, ShipLocation}};
use infinity_core::consts::{CATEGORY_SHIP, FLAG_CARGO, dogma::{jump_drive::*, ATTR_CONSUMPTION_TYPE, ATTR_CONSUMPTION_QUANTITY, EFFECT_CYNO_GENERATION}};
use infinity_service::call::Call;
use std::sync::Arc;

async fn command(c: &mut Client, mobile: bool, first: i64, field: i64, dest: i64) -> CallResult {
    let system = c.session.int("solarsystemid").unwrap();
    let args = if mobile { [Value::Int(first), Value::Int(dest), Value::Int(field)] }
        else { [Value::Int(first), Value::Int(field), Value::Int(dest)] };
    beyonce::dispatch(c, &Call { request: None, service: "beyonce", method: if mobile { "CmdJumpToFleetDeployableBeacon" } else { "CmdJumpToFleetModuleBeacon" },
        args: &args, kwargs: &Value::None, bound: true, bind_params: Some(&Value::Int(system)) }).await.unwrap()
}

async fn scenario(mobile: bool, short: bool) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let hull = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_SHIP)
        && ty.attribute(ATTR_JUMP_RANGE).is_some_and(|value| value > 0.0)
        && ty.attribute(ATTR_JUMP_FUEL_AMOUNT).is_some_and(|value| value > 0.0)
        && ty.attribute(ATTR_JUMP_TARGET_BEACON_LIST).is_some_and(|list| sde.typelists.contains(list as i64, 21094,
            sde.types.get(21094).unwrap().group_id, sde.types.get(21094).unwrap().category_id)))
        .expect("published ordinary-cyno jump hull").type_id;
    let profile = sde.space_components.cyno(57319).unwrap();
    let legal = |id| sde.map.system(id).is_some_and(|row| (infinity_core::consts::KNOWN_SPACE_SYSTEM_START..infinity_core::consts::WORMHOLE_SYSTEM_START).contains(&id)
        && row.region_id.is_some_and(|region| !profile.disallow_in_triglavian || region != 10000070)
        && row.security.is_some_and(|security| security < profile.max_security.min(0.5))
        && row.x.is_some() && row.y.is_some() && row.z.is_some()
        && sde.map.celestials(id).any(|row| row.x.is_some() && row.y.is_some() && row.z.is_some()));
    let (origin, dest, distance) = sde.map.all_celestials().find_map(|row| {
        let gate = sde.map.stargate(row.item_id)?;
        let (origin, dest) = (gate.solar_system_id?, gate.dest_solar_system_id?);
        let (a, b) = (sde.map.system(origin)?, sde.map.system(dest)?);
        let distance = space::dist([a.x?, a.y?, a.z?], [b.x?, b.y?, b.z?]) / 9_460_730_472_580_800.0;
        let raw = distance * sde.types.attribute(hull, ATTR_JUMP_FUEL_AMOUNT)?;
        (origin != dest && legal(origin) && legal(dest) && distance > 0.0
            && distance <= sde.types.attribute(hull, ATTR_JUMP_RANGE)?
            && raw > 2.0 && (0.000_01..0.999_99).contains(&raw.fract())).then_some((origin, dest, distance))
    }).expect("legal ordinary-space cyno system pair");
    let world = space::World::new(db.clone(), sde.clone(), 0);
    if mobile {
        let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
        fixture::start_content_host(&config, &db, &sde, &world).await;
        let policy = crate::lua::content_policy(crate::lua::content::fields_deployables::NAMESPACE).unwrap();
        assert_eq!(policy.version(), "7-mobile-inhibitors");
        assert!(policy.fields_deployables().unwrap().cyno(57319));
    }
    let source_fuel = sde.types.attribute(21096, ATTR_CONSUMPTION_TYPE).unwrap() as i32;
    let source_specs = [ShipItemSpec { type_id: source_fuel, flag_id: FLAG_CARGO, quantity: 10000, singleton: false, online: false, attributes: &[] },
        ShipItemSpec { type_id: 57319, flag_id: FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] }];
    let duration = sde.dogma.effect(EFFECT_CYNO_GENERATION).unwrap().duration_attribute_id.unwrap();
    let mut source = effects_fixture::in_space(&db, &sde, 21096, EFFECT_CYNO_GENERATION,
        &[(duration, 120_000.0), (ATTR_CONSUMPTION_QUANTITY, 1.0)], &source_specs, Some(dest), Some(&world)).await;
    let fuel_type = sde.types.attribute(hull, ATTR_JUMP_FUEL_TYPE).unwrap() as i32;
    let quantity = if short { 1 } else { 1_000_000 };
    let stock = [ShipItemSpec { type_id: fuel_type, flag_id: FLAG_CARGO, quantity, singleton: false, online: false, attributes: &[] },
        ShipItemSpec { type_id: infinity_core::consts::TYPE_CAPSULE, flag_id: FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] }];
    let traveler = fixture::create_ship(&db, hull, ShipLocation::Space { system: dest }, &stock).await.unwrap();
    admit_fixture_ship(&db, &world, dest, traveler.character, traveler.ship, true).await;
    assert_eq!(world.ball(dest, traveler.ship).await.unwrap().type_id, hull,
        "the scene must admit the actual persisted jump hull, not a capsule stand-in");
    let login = crate::handshake::Login { user_id: traveler.account, user_name: "test".into(), role: 0,
        client_id: traveler.character, session_id: traveler.character, language_id: "EN".into() };
    let (_listener, _peer, mut c) = crate::services::tests::connected_client(db.clone(), sde.clone(), world.clone(), Arc::new(infinity_config::Config::default()), login).await;
    c.session.apply(vec![("userid", Value::Int(traveler.account)), ("charid", Value::Int(traveler.character)),
        ("corpid", Value::Int(1)), ("shipid", Value::Int(traveler.ship)), ("solarsystemid", Value::Int(dest)), ("solarsystemid2", Value::Int(dest))]);
    let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
    c.notify_tx = tx.clone();
    world.register_pilot(traveler.character, tx);
    world.set_online_session(traveler.character, infinity_core::session::OnlineSession::from_session(&c.session));
    let mut deployed = None;
    let result = crate::tests::catch_scenario(async {
        let fleet = crate::services::drones::tests::resources::fleet::form_fleet(&mut source.client, dest,
            source.fixture.character, source.fixture.ship, traveler.character, traveler.ship).await.unwrap();
        c.session.apply(vec![("fleetid", Value::Int(fleet))]);
        transport::relocate(&mut c, transport::Destination::Space { system: origin, position: [0.0; 3] }).await.unwrap();
        let field = if mobile {
            fixture::park_clear_for_depot(&world, &sde, dest, source.fixture.ship).await;
            let source_item = source.fixture.items[2];
            let item = fixture::native_drop_item(&mut source.client, dest, source_item).await;
            deployed = Some(item);
            assert!(world.after(dest, infinity_core::time::seconds_to_ms(profile.activate_seconds as f64 + 1.0)).await);
            assert!(crate::services::fleets::deployable_beacons::target(traveler.character, item, dest).is_some());
            item
        } else {
            let identity = Identity::from_session(&source.client.session);
            let name = effects_fixture::effect_name(&sde, EFFECT_CYNO_GENERATION);
            crate::services::effects::lifecycle::activate(&identity, &db, &world, &sde, Some(dest), source.client.notify_tx.clone(),
                source.fixture.account, source.module, &name, None, 0, |_| Ok(())).await.unwrap();
            assert!(world.after(dest, 1000).await);
            let owner = source.fixture.character;
            world.with(dest, move |s| s.balls().find(|ball| ball.type_id == 21094 && ball.owner_id == owner).map(|ball| ball.id)).await.flatten().unwrap()
        };
        let beacon_event = if mobile { "OnFleetJumpBeaconDeployableChange" } else { "OnFleetJumpBeaconModuleChange" };
        assert!(std::iter::from_fn(|| source.rx.try_recv().ok()).any(|(name, _)| name == beacon_event),
            "the live fleet source publishes discovery before travel");
        let first = if mobile { field } else { source.fixture.character };
        let ship = traveler.ship;
        let before = world.with(origin, move |s| {
            assert!(s.set_condition_fraction_mask(ship, 0b110, 0.5));
            s.combat_health_scalars(ship).unwrap()
        }).await.unwrap();
        let timers_before = infinity_storage::dao::characters::jump_timers::get(&db, traveler.character).await.unwrap().unwrap();
        let (arrival_center, arrival_radius) = world.with(dest, move |s| {
            let beacon = s.sampled_ball(field).expect("live destination source");
            let configured = if mobile {
                s.sde().unwrap().types.attribute(beacon.type_id, ATTR_SPAWN_RADIUS)
            } else {
                beacon.slim.iter().find(|(key, _)| *key == "cynosuralFieldSpawnRadius")
                    .and_then(|(_, value)| value.as_float())
            };
            (beacon.pos, configured.filter(|value| value.is_finite() && *value > 0.0).unwrap_or(5_000.0))
        }).await.unwrap();
        let raw_fuel = world.with(origin, move |s| s.with_combat_fit(ship,
            |fit, key, _| fit.dogma.value(key, ATTR_JUMP_FUEL_AMOUNT))).await.flatten().unwrap() * distance;
        if !short {
            assert!((0.000_01..0.999_99).contains(&raw_fuel.fract()),
                "the actual fitted bill must distinguish direct-jump floor from module ceil");
        }
        let expected_fuel = ((raw_fuel * 1_000_000.0).round() / 1_000_000.0).floor() as i64;
        if short { assert!(expected_fuel > quantity, "the fitted direct-jump bill must exceed available fuel"); }
        let outcome = command(&mut c, mobile, first, field, dest).await;
        if short {
            assert!(matches!(outcome, Err(CallError::User { .. })), "short fuel must refuse: {outcome:?}");
            assert_eq!(c.session.int("solarsystemid"), Some(origin));
            assert!(world.ball(origin, ship).await.is_some());
            assert!(world.ball(dest, ship).await.is_none());
            assert_eq!(infinity_storage::dao::characters::jump_timers::get(&db, traveler.character).await.unwrap().unwrap(), timers_before);
            let charge = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, origin, ship).await.unwrap().unwrap();
            assert!((charge.level - charge.capacity).abs() < 1e-6, "refusal restores the unpaid recharged capacitor");
        } else {
            outcome.unwrap();
            assert_eq!(c.session.int("solarsystemid"), Some(dest));
            assert!(world.ball(origin, ship).await.is_none());
            assert!(world.ball(dest, ship).await.is_some());
            let arrival = world.ball(dest, ship).await.unwrap();
            let offset = space::dist(arrival.pos, arrival_center);
            assert!(offset > 0.0 && offset <= arrival_radius,
                "jump arrival must be scattered inside the actual source volume: {offset} / {arrival_radius}");
            let after = world.with(dest, move |s| s.combat_health_scalars(ship).unwrap()).await.unwrap();
            assert_eq!(&after.0[1..], &before.0[1..], "armor and hull damage survive the transfer");
            let timers = infinity_storage::dao::characters::jump_timers::get(&db, traveler.character).await.unwrap().unwrap();
            assert!(timers.activation > infinity_core::time::filetime_now() && timers.fatigue > timers.activation);
            let args = [Value::Int(traveler.character)];
            let rpc = crate::services::station::dispatch(&mut c, &Call { request: None, service: "jumpTimers", method: "GetTimers", args: &args,
                kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap().unwrap();
            assert_eq!(rpc, crate::services::ship::jump_drive::timer_values(timers));
            let updates: Vec<_> = std::iter::from_fn(|| notices.try_recv().ok()).collect();
            assert!(updates.iter().any(|(name, _)| name == "OnJumpTimersUpdated"));
            assert!(updates.iter().any(|(name, _)| name == "OnItemChange"), "committed fuel spend reaches the travelling client");
            let charge = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, dest, ship).await.unwrap().unwrap();
            assert!(charge.level < charge.capacity);
            assert!(command(&mut c, mobile, first, field, dest).await.is_err());
        }
        let items = infinity_service::items::load_items(&db, &sde, infinity_storage::dao::items::loading::ItemQuery::Location(traveler.ship)).await.unwrap();
        let fuel = items.iter().find(|item| item.item_id == traveler.items[0]).unwrap();
        assert_eq!(fuel.quantity, quantity - if short { 0 } else { expected_fuel }, "exact direct-jump fuel bill");
        assert!(items.iter().any(|item| item.item_id == traveler.items[1] && item.quantity == 1));
        if !short {
            let projected = world.with(dest, move |s| s.resident_fit(ship, |fit, _| fit.cycle_cargo.carry())).await.flatten().unwrap();
            assert_eq!(projected.iter().find(|item| item.item_id == fuel.item_id).unwrap().quantity, fuel.quantity, "destination cannot resurrect pre-spend fuel");
        }
    }).await;
    crate::services::fleets::lifecycle::leave(&world, traveler.character);
    crate::services::fleets::lifecycle::leave(&world, source.fixture.character);
    if let Some(item) = deployed {
        world.remove_ball(dest, item).await;
        // Source fixture owns the launched root; teardown removes its lifecycle and jobs.
        if !source.fixture.items.contains(&item) { source.fixture.items.push(item); }
    }
    fixture::cleanup_ship(&db, Some(&world), traveler).await.unwrap();
    effects_fixture::teardown(&db, source).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn module_cyno_jump_preserves_assets_and_persists_character_timers() { scenario(false, false).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and active mobile-cyno content; run in its own process"]
async fn mobile_cyno_jump_uses_actual_deployment_and_post_spend_cargo() { scenario(true, false).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn refused_jump_fuel_preserves_ship_capacitor_and_timers() { scenario(false, true).await; }
