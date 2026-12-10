//! Real bound portal commands, source lifecycle revocation and atomic assets.
use super::*;
use crate::services::{effects::tests::fixture as effects_fixture, tests::fixture::{self, ShipItemSpec, ShipLocation}};
use infinity_core::consts::{CATEGORY_SHIP, FLAG_CARGO, FLAG_FITTING_FIRST, dogma::{EFFECT_CYNO_GENERATION, ATTR_CONSUMPTION_QUANTITY, ATTR_CONSUMPTION_TYPE}};
use infinity_service::call::Call;
use std::sync::{Arc, atomic::Ordering};
use infinity_storage::dao::items::loading::ItemQuery;

async fn rpc(c: &mut Client, method: &str, args: &[Value]) -> CallResult {
    let system = Value::Int(c.session.int("solarsystemid").unwrap());
    super::super::beyonce::dispatch(c, &Call { request: None, service: "beyonce", method, args, kwargs: &Value::None, bound: true, bind_params: Some(&system) }).await.unwrap()
}

async fn join(leader: &mut Client, member: &mut Client, fleet: i64, kind: i32) {
    let bind = Value::Int(fleet);
    let args = [Value::Int(member.session.int("charid").unwrap()), Value::None, Value::None, Value::None];
    crate::services::fleets::dispatch(leader, &Call { request: None, service: "fleetObjectHandler", method: "Invite", args: &args,
        kwargs: &Value::None, bound: true, bind_params: Some(&bind) }).await.unwrap().unwrap();
    let args = [Value::Int(i64::from(kind))];
    crate::services::fleets::dispatch(member, &Call { request: None, service: "fleetObjectHandler", method: "AcceptInvite", args: &args,
        kwargs: &Value::None, bound: true, bind_params: Some(&bind) }).await.unwrap().unwrap();
}

async fn scenario(portal: usize, mobile: bool, short: bool, denied: bool) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let (portal_type, effect, family, _) = PORTALS[portal];
    let generator = [21096, 28646, 52694][portal];
    let legal = |id| sde.map.system(id).is_some_and(|s| s.security.is_some_and(|security| security < 0.5)
        && s.x.is_some() && s.y.is_some() && s.z.is_some()
        && (infinity_core::consts::KNOWN_SPACE_SYSTEM_START..infinity_core::consts::WORMHOLE_SYSTEM_START).contains(&id)
        && s.region_id != Some(10000070) && sde.map.celestials(id).any(|c| c.x.is_some() && c.y.is_some() && c.z.is_some()));
    let (origin, dest) = sde.map.all_celestials().find_map(|c| {
        let source = c.solar_system_id.filter(|id| legal(*id))?;
        sde.map.all_celestials().find_map(|other| {
            let dest = other.solar_system_id.filter(|id| *id != source && legal(*id))?;
            let d = jump_drive::distance(&sde, source, dest).ok()?;
            (d < 1.0).then_some((source, dest))
        })
    }).expect("nearby legal cyno pair");
    let world = space::World::new(db.clone(), sde.clone(), 0);
    let stock = if short { 1 } else { 100_000_000 };
    let isotope_types = [16274, 17887, 17888, 17889];
    let fuel_specs: Vec<_> = isotope_types.into_iter().map(|type_id| ShipItemSpec { type_id, flag_id: FLAG_CARGO,
        quantity: stock, singleton: false, online: false, attributes: &[] }).collect();
    let duration = sde.dogma.effect(effect).unwrap().duration_attribute_id.unwrap();
    let mut provider = effects_fixture::in_space(&db, &sde, portal_type, effect,
        &[(duration, 300_000.0), (ATTR_CONSUMPTION_QUANTITY, 0.0)], &fuel_specs, Some(origin), Some(&world)).await;
    let source_fuel = sde.types.attribute(generator, ATTR_CONSUMPTION_TYPE).unwrap() as i32;
    let source_specs = [ShipItemSpec { type_id: source_fuel, flag_id: FLAG_CARGO, quantity: 10000, singleton: false, online: false, attributes: &[] },
        ShipItemSpec { type_id: 57319, flag_id: FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] }];
    let cyno_duration = sde.dogma.effect(EFFECT_CYNO_GENERATION).unwrap().duration_attribute_id.unwrap();
    let mut source = effects_fixture::in_space(&db, &sde, generator, EFFECT_CYNO_GENERATION,
        &[(cyno_duration, 300_000.0), (ATTR_CONSUMPTION_QUANTITY, 1.0)], &source_specs, Some(origin), Some(&world)).await;
    let eligible = [ATTR_PORTAL_ELIGIBLE, ATTR_COVERT_PORTAL_ELIGIBLE, ATTR_INDUSTRIAL_PORTAL_ELIGIBLE][portal];
    let hull = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && t.attribute(ATTR_JUMP_RANGE).unwrap_or(0.0) == 0.0
        && if denied { t.attribute(eligible).unwrap_or(if portal == 0 { 1.0 } else { 0.0 }) == 0.0 }
        else if portal == 0 { t.attribute(eligible).is_none() }
        else { t.attribute(eligible).is_some_and(|value| value > 0.0) }).expect("non-drive passenger hull").type_id;
    let traveler = fixture::create_ship(&db, hull, ShipLocation::Space { system: origin }, &[
        ShipItemSpec { type_id: 499, flag_id: FLAG_FITTING_FIRST, quantity: 1, singleton: true, online: true, attributes: &[] },
        ShipItemSpec { type_id: 34, flag_id: FLAG_CARGO, quantity: 17, singleton: false, online: false, attributes: &[] },
    ]).await.unwrap();
    if short { infinity_storage::dao::items::dogma::set_override(&db, traveler.ship, ATTR_MASS, 1e15).await.unwrap(); }
    assert!(infinity_storage::dao::items::combat::apply_loads(&db, traveler.ship, &[(traveler.items[0], FLAG_FITTING_FIRST, 210, 3, 0, None)]).await.unwrap());
    effects_fixture::admit(&db, &world, origin, effects_fixture::ball(traveler.ship, hull, traveler.character, Some(traveler.character), 0.0)).await;
    let login = crate::handshake::Login { user_id: traveler.account, user_name: "test".into(), role: 0, client_id: traveler.character,
        session_id: traveler.character, language_id: "EN".into() };
    let (_listener, _peer, mut c) = crate::services::tests::connected_client(db.clone(), sde.clone(), world.clone(), Arc::new(infinity_config::Config::default()), login).await;
    c.session.apply(vec![("userid", Value::Int(traveler.account)), ("charid", Value::Int(traveler.character)), ("corpid", Value::Int(1)),
        ("shipid", Value::Int(traveler.ship)), ("solarsystemid", Value::Int(origin)), ("solarsystemid2", Value::Int(origin))]);
    let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
    c.notify_tx = tx.clone();
    world.register_pilot(traveler.character, tx);
    world.set_online_session(traveler.character, infinity_core::session::OnlineSession::from_session(&c.session));
    let mut deployed = None;
    let result = crate::tests::catch_scenario(async {
        fleets::dispatch(&mut provider.client, &Call { request: None, service: "fleetObjectHandler", method: "CreateFleet", args: &[],
            kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap().unwrap();
        let fleet = provider.client.bound.values().find_map(|(service, value)| (service == "fleetObjectHandler").then(|| value.as_int()).flatten()).unwrap();
        let bind = Value::Int(fleet);
        let provider_kind = world.ball(origin, provider.fixture.ship).await.unwrap().type_id;
        let init = [Value::Int(i64::from(provider_kind)), Value::None, Value::None];
        fleets::dispatch(&mut provider.client, &Call { request: None, service: "fleetObjectHandler", method: "Init", args: &init,
            kwargs: &Value::None, bound: true, bind_params: Some(&bind) }).await.unwrap().unwrap();
        join(&mut provider.client, &mut c, fleet, hull).await;
        let source_kind = world.ball(origin, source.fixture.ship).await.unwrap().type_id;
        join(&mut provider.client, &mut source.client, fleet, source_kind).await;
        super::super::transport::relocate(&mut source.client, super::super::transport::Destination::Space { system: dest, position: [0.0; 3] }).await.unwrap();
        let field = if mobile {
            let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
            fixture::start_content_host(&config, &db, &sde, &world).await;
            fixture::park_clear_for_depot(&world, &sde, dest, source.fixture.ship).await;
            let item = fixture::native_drop_item(&mut source.client, dest, source.fixture.items[2]).await;
            deployed = Some(item);
            let profile = sde.space_components.cyno(57319).unwrap();
            assert!(world.after(dest, infinity_core::time::seconds_to_ms(profile.activate_seconds as f64 + 1.0)).await);
            item
        } else {
            let identity = Identity::from_session(&source.client.session);
            let name = effects_fixture::effect_name(&sde, EFFECT_CYNO_GENERATION);
            crate::services::effects::lifecycle::activate(&identity, &db, &world, &sde, Some(dest), source.client.notify_tx.clone(),
                source.fixture.account, source.module, &name, None, 0, |_| Ok(())).await.unwrap();
            assert!(world.after(dest, 1000).await);
            let owner = source.fixture.character;
            world.with(dest, move |s| s.balls().find(|b| b.type_id == family && b.owner_id == owner).map(|b| b.id)).await.flatten().unwrap()
        };
        let provider_ship = provider.fixture.ship;
        let passenger_ship = traveler.ship;
        source.system = dest;
        let point = world.with(origin, move |s| {
            let provider = s.sampled_ball(provider_ship).unwrap();
            let passenger = s.sampled_ball(passenger_ship).unwrap();
            space::add(provider.pos, [f64::from(provider.radius) + f64::from(passenger.radius) + 100.0, 0.0, 0.0])
        }).await.unwrap();
        assert!(super::super::transition_fixture::place_stopped(&world, origin, passenger_ship, point).await);
        let first = if mobile { field } else { source.fixture.character };
        let open_args = if mobile { [Value::Int(first), Value::Int(dest), Value::Int(field)] }
            else { [Value::Int(first), Value::Int(field), Value::Int(dest)] };
        let open_method = if mobile { "CmdBridgeToFleetDeployableBeacon" } else { "CmdBridgeToFleetModuleBeacon" };
        rpc(&mut provider.client, open_method, &open_args).await.unwrap();
        assert!(world.after(origin, 1000).await);
        assert!(std::iter::from_fn(|| provider.rx.try_recv().ok()).any(|(name, args)| name == "OnBridgeModeChange" && args.len() == 4 && args[3] == Value::Bool(true)));
        let args = [Value::Int(provider.fixture.character), Value::Int(provider_ship), Value::Int(field), Value::Int(dest)];
        let old = fleets::bridges::target(traveler.character, provider.fixture.character, provider_ship, field, dest).unwrap();
        if portal == 0 && !short {
            let bind = Value::Int(fleet);
            let leader_args = [Value::Int(traveler.character)];
            crate::services::fleets::dispatch(&mut provider.client, &Call { request: None, service: "fleetObjectHandler", method: "MakeLeader", args: &leader_args,
                kwargs: &Value::None, bound: true, bind_params: Some(&bind) }).await.unwrap().unwrap();
            let (outcome, ()) = tokio::join!(rpc(&mut c, "CmdJumpThroughFleet", &args), async {
                assert!(world.after(origin, 1000).await);
                crate::services::fleets::dispatch(&mut provider.client, &Call { request: None, service: "fleetObjectHandler", method: "LeaveFleet", args: &[],
                    kwargs: &Value::None, bound: true, bind_params: Some(&bind) }).await.unwrap().unwrap();
            });
            assert!(outcome.is_err(), "captured generation cannot consume after its seat leaves");
            assert!(old.generation.load(Ordering::Acquire));
            assert_eq!(c.session.int("solarsystemid"), Some(origin));
            assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(name, args)| name == "OnBridgeModeChange" && args.len() == 4 && args[3] == Value::Bool(false)));
            let kind = world.ball(origin, provider_ship).await.unwrap().type_id;
            join(&mut c, &mut provider.client, fleet, kind).await;
            assert!(world.after(origin, 1000).await);
            rpc(&mut provider.client, open_method, &open_args).await.unwrap();
            assert!(world.after(origin, 1000).await);
        }
        let before = world.with(origin, move |s| {
            assert!(s.set_condition_fraction_mask(passenger_ship, 0b110, 0.5));
            s.combat_health_scalars(passenger_ship).unwrap()
        }).await.unwrap();
        let provider_before = infinity_service::items::load_items(&db, &sde, ItemQuery::Location(provider_ship)).await.unwrap();
        let passenger_before = infinity_service::items::load_items(&db, &sde, ItemQuery::Location(passenger_ship)).await.unwrap();
        let timers_before = jump_timers::get(&db, traveler.character).await.unwrap().unwrap();
        let module = provider.module;
        let d = jump_drive::distance(&sde, origin, dest).unwrap();
        let bill = if denied { None } else { Some(world.with(origin, move |s| {
            let (fuel, rate, factor, extra) = s.resident_fit(provider_ship, |fit, _| (
                fit.dogma.value(Key::Ship, ATTR_JUMP_FUEL_TYPE), fit.dogma.value(Key::Ship, ATTR_JUMP_FUEL_AMOUNT),
                fit.dogma.value(Key::Module(module), ATTR_PORTAL_MASS_FACTOR), fit.dogma.value(Key::Module(module), ATTR_PORTAL_FUEL_ADD))).unwrap();
            let mass = s.resident_fit(passenger_ship, |fit, _| fit.dogma.value(Key::Ship, ATTR_MASS)).unwrap();
            let factor = if factor > 0.0 { factor } else { [1.5e-9, 2e-7, 1e-9][portal] };
            (fuel as i32, (d * mass * factor * rate + extra).ceil() as i64)
        }).await.unwrap()) };
        let outcome = rpc(&mut c, "CmdJumpThroughFleet", &args).await;
        let after = infinity_service::items::load_items(&db, &sde, ItemQuery::Location(provider_ship)).await.unwrap();
        assert_eq!(world.ball(origin, provider_ship).await.unwrap().id, provider_ship, "provider remains in source scene");
        assert_eq!(provider.client.session.int("solarsystemid"), Some(origin));
        let timers = jump_timers::get(&db, traveler.character).await.unwrap().unwrap();
        if short || denied {
            assert!(matches!(outcome, Err(CallError::User { .. })), "refused passage: {outcome:?}");
            assert_eq!(c.session.int("solarsystemid"), Some(origin));
            assert_eq!(timers, timers_before);
            assert_eq!(after.iter().map(|i| (i.item_id, i.quantity)).collect::<Vec<_>>(), provider_before.iter().map(|i| (i.item_id, i.quantity)).collect::<Vec<_>>());
        } else {
            outcome.unwrap();
            assert_eq!(c.session.int("solarsystemid"), Some(dest));
            assert!(world.ball(origin, passenger_ship).await.is_none());
            assert!(world.ball(dest, passenger_ship).await.is_some());
            assert_eq!(&world.with(dest, move |s| s.combat_health_scalars(passenger_ship).unwrap()).await.unwrap().0[1..], &before.0[1..]);
            assert!(timers.activation > filetime_now() && timers.fatigue > timers.activation);
            let (fuel_type, units) = bill.unwrap();
            let sum = |rows: &[Item]| rows.iter().filter(|i| i.type_id == fuel_type).map(|i| i.quantity).sum::<i64>();
            assert_eq!(sum(&provider_before) - sum(&after), units, "provider pays exact ceil bill once");
            let projected = world.with(origin, move |s| s.resident_fit(provider_ship, |fit, _| fit.cycle_cargo.carry())).await.flatten().unwrap();
            assert_eq!(sum(&projected), sum(&after), "provider retains its own post-payment cargo");
        }
        let passenger_after = infinity_service::items::load_items(&db, &sde, ItemQuery::Location(passenger_ship)).await.unwrap();
        assert_eq!(passenger_after.iter().map(|i| (i.item_id, i.quantity)).collect::<Vec<_>>(), passenger_before.iter().map(|i| (i.item_id, i.quantity)).collect::<Vec<_>>());
        let location = if short || denied { origin } else { dest };
        let loaded = world.with(location, move |s| s.resident_fit(passenger_ship, |fit, _| fit.loaded_seeds().to_vec())).await.flatten().unwrap();
        let projected = world.with(location, move |s| s.resident_fit(passenger_ship, |fit, _| fit.cycle_cargo.carry())).await.flatten().unwrap();
        assert_eq!(projected.iter().map(|i| (i.item_id, i.quantity)).collect::<Vec<_>>(),
            passenger_after.iter().filter(|i| !i.singleton && i.flag_id == FLAG_CARGO).map(|i| (i.item_id, i.quantity)).collect::<Vec<_>>(),
            "passenger never receives the provider's cargo projection");
        assert!(loaded.iter().any(|seed| seed.type_id == Some(210) && seed.quantity == 3), "actual loaded ammunition survives");
    }).await;
    fleets::lifecycle::leave(&world, traveler.character);
    fleets::lifecycle::leave(&world, provider.fixture.character);
    fleets::lifecycle::leave(&world, source.fixture.character);
    if let Some(item) = deployed {
        world.remove_ball(dest, item).await;
        if !source.fixture.items.contains(&item) { source.fixture.items.push(item); }
    }
    fixture::cleanup_ship(&db, Some(&world), traveler).await.unwrap();
    effects_fixture::teardown(&db, provider).await;
    effects_fixture::teardown(&db, source).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn ordinary_portal_mobile_passenger_preserves_assets_and_revokes_departed_generation() { scenario(0, true, false, false).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn covert_portal_module_passenger_pays_provider_and_persists_timers() { scenario(1, false, false, false).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn industrial_portal_module_passenger_preserves_loaded_and_condition() { scenario(2, false, false, false).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn portal_insufficient_provider_fuel_preserves_both_ships_and_timers() { scenario(0, false, true, false).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn covert_portal_ineligible_passenger_preserves_assets() { scenario(1, false, false, true).await; }
