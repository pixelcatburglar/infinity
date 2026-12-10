//! Full Conduit consumers over original connected request children.
//! Fleet setup uses ordinary service handlers; travel uses the real bound wire
//! RPC. Every passenger has its own socket, registration and session identity.
use super::*;
use crate::client::tests::panic_containment::{call_req, response_observing, select, session};
use crate::services::{effects::tests::fixture as effects_fixture, tests::fixture::{self, ShipItemSpec, ShipLocation}, fleets};
use infinity_core::consts::{CATEGORY_SHIP, FLAG_CARGO, FLAG_FITTING_FIRST, dogma::{ATTR_CPU_OUTPUT, ATTR_POWER_OUTPUT, EFFECT_CYNO_GENERATION, ATTR_CONSUMPTION_QUANTITY, ATTR_CONSUMPTION_TYPE}};
use infinity_service::call::Call;
use infinity_wire::{conn::Conn, macho::{Packet, Address, cmd}};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Outcome { Success, Busy, Fuel, Cancel, Zero, CarrierSuccess, CarrierFuel }

async fn fleet_call(c: &mut Client, fleet: Option<i64>, method: &str, args: &[Value]) -> Value {
    let bind = fleet.map(Value::Int);
    fleets::dispatch(c, &Call { request: None, service: "fleetObjectHandler", method, args, kwargs: &Value::None,
        bound: fleet.is_some(), bind_params: bind.as_ref() }).await.unwrap().unwrap()
}
async fn connect(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, world: &Arc<space::World>, f: &fixture::ShipFixture, system: i64) -> (Client, Conn) {
    let (constellation, region) = super::super::ancestry(sde, system).unwrap();
    infinity_storage::dao::characters::ship::location(db, f.character, system, constellation, region).await.unwrap();
    let login = crate::handshake::Login { user_id: f.account, user_name: "conduit".into(), role: 0,
        client_id: f.account, session_id: f.account, language_id: "EN".into() };
    let (_listener, peer, mut client) = crate::services::tests::connected_client(db.clone(), sde.clone(), world.clone(), Arc::new(infinity_config::Config::default()), login).await;
    client.session.apply(vec![("userid", Value::Int(f.account)), ("charid", Value::Int(f.character)), ("corpid", Value::Int(1)),
        ("shipid", Value::Int(f.ship)), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system)),
        ("constellationid", Value::Int(constellation)), ("regionid", Value::Int(region))]);
    world.register_pilot(f.character, client.notify_tx.clone());
    world.set_online_session(f.character, OnlineSession::from_session(&client.session));
    let addr = peer.peer_addr().unwrap();
    (client, Conn::new(peer, addr))
}
async fn start(client: Client) -> (oneshot::Sender<()>, oneshot::Receiver<()>, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let account = client.login.user_id;
    let mut registration = crate::live_sessions::register(account, false).unwrap();
    registration.wait_for_predecessor().await;
    let mut caller = registration.caller_guard();
    let mut completed = registration.failure_target(&caller);
    caller.disarm();
    let run = client.run(registration);
    let (cancel, cancelled) = oneshot::channel();
    let (dropped, dropped_receipt) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut run = Box::pin(run);
        tokio::select! {
            result = &mut run => result,
            _ = cancelled => {
                drop(run);
                let _ = dropped.send(());
                let (leave, _) = completed.completed().await.expect("original cleanup owner lost");
                assert!(leave, "cleanup must checkpoint the original Client at its final location");
                Ok(())
            }
        }
    });
    (cancel, dropped_receipt, task)
}
async fn bound_request(peer: &mut Conn, account: i64, system: i64, method: &str, args: Vec<Value>, id: i64) -> Address {
    let address = Address::Client { client_id: account, call_id: Value::Int(id), service: None };
    let inner = Value::tuple([Value::str(method), Value::Tuple(args), Value::Dict(vec![])]);
    peer.send(&call_req(address.clone(), account, "beyonce", "MachoBindObject", vec![Value::Int(system), inner]).to_value()).await.unwrap();
    address
}
fn record(packet: &Packet, events: &mut Vec<String>) {
    if packet.command == cmd::SESSIONCHANGENOTIFICATION { events.push("SessionChange".into()); }
    if let Address::Broadcast { broadcast_id, .. } = &packet.destination {
        if let Some(name) = broadcast_id.as_text().filter(|name| name.starts_with("OnGroupJump")) { events.push(name.into_owned()); }
    }
}
async fn ordinary(peer: &mut Conn, account: i64) -> Vec<String> {
    let source = Address::Client { client_id: account, call_id: Value::Int(90), service: None };
    peer.send(&call_req(source.clone(), account, "charUnboundMgr", "GetCohortsForUser", vec![]).to_value()).await.unwrap();
    let mut events = Vec::new();
    assert_eq!(response_observing(peer, &source, |packet| record(packet, &mut events)).await.command, cmd::CALL_RSP);
    events
}

async fn scenario(industrial: bool, outcome: Outcome) {
    let carrier = matches!(outcome, Outcome::CarrierSuccess | Outcome::CarrierFuel);
    let outcome = match outcome { Outcome::CarrierSuccess => Outcome::Success, Outcome::CarrierFuel => Outcome::Fuel, other => other };
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let portal = if carrier { 0 } else if industrial { 2 } else { 1 };
    let (portal_type, _, family, _) = PORTALS[portal];
    let eligible = if carrier { ATTR_CARRIER_CONDUIT_ELIGIBLE }
        else if industrial { ATTR_INDUSTRIAL_CONDUIT_ELIGIBLE } else { ATTR_BLACK_OPS_CONDUIT_ELIGIBLE };
    let hull = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && t.attribute(ATTR_CONDUIT_FUEL_AMOUNT).is_some_and(|v| v > 0.0)
        && t.attribute(ATTR_CONDUIT_PASSENGERS).is_some_and(|v| v >= 2.0)
        && t.attribute(ATTR_CONDUIT_PASSENGER_ATTRIBUTE).map_or(!carrier, |v| v == f64::from(eligible) || (!carrier && v == 0.0))
        && (!carrier || t.attribute(ATTR_CAN_JUMP).is_some_and(|v| v > 0.0))
        && t.attribute(ATTR_JUMP_TARGET_BEACON_LIST).is_some_and(|list| {
            let ty = sde.types.get(family).unwrap();
            sde.typelists.contains(list as i64, family, ty.group_id, ty.category_id)
        })).expect("actual conduit hull").type_id;
    let passenger_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && infinity_dogma::base_attribute(Some(t), sde.dogma.attribute(eligible), eligible) > 0.0
        && t.attribute(ATTR_JUMP_RANGE).unwrap_or(0.0) == 0.0).expect("eligible non-drive passenger").type_id;
    let legal = |id| sde.map.system(id).is_some_and(|s| s.security.is_some_and(|v| v < 0.5) && s.region_id != Some(10000070)
        && s.x.is_some() && s.y.is_some() && s.z.is_some() && sde.map.celestials(id).any(|c| c.x.is_some() && c.y.is_some() && c.z.is_some())
        && (infinity_core::consts::KNOWN_SPACE_SYSTEM_START..infinity_core::consts::WORMHOLE_SYSTEM_START).contains(&id));
    let (origin, dest, distance) = sde.map.all_celestials().find_map(|c| {
        let g = sde.map.stargate(c.item_id)?;
        let (a, b) = (g.solar_system_id?, g.dest_solar_system_id?);
        let (x, y) = (sde.map.system(a)?, sde.map.system(b)?);
        let distance = space::dist([x.x?, x.y?, x.z?], [y.x?, y.y?, y.z?]) / 9_460_730_472_580_800.0;
        (a != b && legal(a) && legal(b) && distance > 0.0 && distance < sde.types.attribute(hull, ATTR_JUMP_RANGE)?
            && distance * sde.types.attribute(hull, ATTR_CONDUIT_FUEL_AMOUNT)? > 2.0
            && (0.01..0.99).contains(&(distance * sde.types.attribute(hull, ATTR_CONDUIT_FUEL_AMOUNT)?).fract())).then_some((a, b, distance))
    }).expect("legal conduit system pair");
    let world = space::World::new(db.clone(), sde.clone(), 0);
    let isotope = sde.types.attribute(hull, ATTR_JUMP_FUEL_TYPE).unwrap() as i32;
    let stock = if outcome == Outcome::Fuel { 1 } else { 100_000_000 };
    let mut anchor_items = vec![
        ShipItemSpec { type_id: isotope, flag_id: FLAG_CARGO, quantity: stock, singleton: false, online: false, attributes: &[] },
    ];
    if !carrier {
        anchor_items.push(ShipItemSpec { type_id: portal_type, flag_id: FLAG_FITTING_FIRST, quantity: 1, singleton: true, online: true, attributes: &[] });
    }
    let anchor = fixture::create_ship(&db, hull, ShipLocation::Space { system: origin }, &anchor_items).await.unwrap();
    for (attr, value) in [(ATTR_CAPACITOR_CAPACITY, 1e9), (ATTR_RECHARGE_RATE, 1e6), (ATTR_CPU_OUTPUT, 1e9), (ATTR_POWER_OUTPUT, 1e9), (ATTR_CONDUIT_PASSENGERS, 2.0)] {
        infinity_storage::dao::items::dogma::set_override(&db, anchor.ship, attr, value).await.unwrap();
    }
    if carrier {
        // Neutralize the hull's passenger-count percentage bonuses so the
        // two-seat fixture still exercises a willing passenger over its quota.
        for (_, modifier) in sde.types.get(hull).unwrap().modifiers(&sde.dogma, ATTR_CONDUIT_PASSENGERS) {
            infinity_storage::dao::items::dogma::set_override(&db, anchor.ship, modifier.modifying, 0.0).await.unwrap();
        }
    }
    let mut travelers = Vec::new();
    for _ in 0..4 {
        travelers.push(fixture::create_ship(&db, passenger_type, ShipLocation::Space { system: origin }, &[
            ShipItemSpec { type_id: 484, flag_id: FLAG_FITTING_FIRST, quantity: 1, singleton: true, online: true, attributes: &[] },
            ShipItemSpec { type_id: 210, flag_id: FLAG_CARGO, quantity: 7, singleton: false, online: false, attributes: &[] },
        ]).await.unwrap());
    }
    for (index, f) in travelers.iter().enumerate() {
        infinity_storage::dao::items::dogma::set_override(&db, f.ship, ATTR_JUMP_FATIGUE_MULTIPLIER, [0.25, 2.0, 1.0, 1.0][index]).await.unwrap();
    }
    let generator = if industrial || carrier { 21096 } else { 28646 };
    let duration = sde.dogma.effect(EFFECT_CYNO_GENERATION).unwrap().duration_attribute_id.unwrap();
    let source_fuel = sde.types.attribute(generator, ATTR_CONSUMPTION_TYPE).unwrap() as i32;
    let mut source = effects_fixture::in_space(&db, &sde, generator, EFFECT_CYNO_GENERATION,
        &[(duration, 300_000.0), (ATTR_CONSUMPTION_QUANTITY, 1.0)], &[
            ShipItemSpec { type_id: source_fuel, flag_id: FLAG_CARGO, quantity: 10000, singleton: false, online: false, attributes: &[] },
            ShipItemSpec { type_id: 57319, flag_id: FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] },
        ], Some(origin), Some(&world)).await;
    let mut owned = Vec::new();
    for (index, f) in std::iter::once(&anchor).chain(travelers.iter()).enumerate() {
        let kind = if index == 0 { hull } else { passenger_type };
        let x = fixture::space_arena_x(&sde, origin) + index as f64 * 100.0;
        if index > 0 { assert!(infinity_storage::dao::items::combat::apply_loads(&db, f.ship, &[(f.items[0], FLAG_FITTING_FIRST, 210, 3, 0, None)]).await.unwrap()); }
        effects_fixture::admit(&db, &world, origin, effects_fixture::ball(f.ship, kind, f.character, Some(f.character), x)).await;
        owned.push(connect(&db, &sde, &world, f, origin).await);
    }
    let mut deployed = None;
    let result = crate::tests::catch_scenario(async {
        fleet_call(&mut owned[0].0, None, "CreateFleet", &[]).await;
        let fleet = owned[0].0.bound.values().find_map(|(name, v)| (name == "fleetObjectHandler").then(|| v.as_int()).flatten()).unwrap();
        fleet_call(&mut owned[0].0, Some(fleet), "Init", &[Value::Int(i64::from(hull)), Value::None, Value::None]).await;
        for index in 1..5 {
            fleet_call(&mut owned[0].0, Some(fleet), "Invite", &[Value::Int(travelers[index - 1].character), Value::None, Value::None, Value::None]).await;
            fleet_call(&mut owned[index].0, Some(fleet), "AcceptInvite", &[Value::Int(i64::from(passenger_type))]).await;
        }
        fleet_call(&mut owned[4].0, Some(fleet), "SetAcceptsConduitJumpsValue", &[Value::Bool(false)]).await;
        if outcome == Outcome::Zero {
            for (client, _) in owned.iter_mut().take(4).skip(1) {
                fleet_call(client, Some(fleet), "SetAcceptsConduitJumpsValue", &[Value::Bool(false)]).await;
            }
        }
        fleet_call(&mut owned[0].0, Some(fleet), "Invite", &[Value::Int(source.fixture.character), Value::None, Value::None, Value::None]).await;
        let source_type = world.ball(origin, source.fixture.ship).await.unwrap().type_id;
        fleet_call(&mut source.client, Some(fleet), "AcceptInvite", &[Value::Int(i64::from(source_type))]).await;
        super::super::transport::relocate(&mut source.client, super::super::transport::Destination::Space { system: dest, position: [0.0; 3] }).await.unwrap();
        source.system = dest;
        let field = if industrial {
            let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
            fixture::start_content_host(&config, &db, &sde, &world).await;
            fixture::park_clear_for_depot(&world, &sde, dest, source.fixture.ship).await;
            let item = fixture::native_drop_item(&mut source.client, dest, source.fixture.items[2]).await;
            deployed = Some(item);
            let profile = sde.space_components.cyno(57319).unwrap();
            assert!(world.after(dest, infinity_core::time::seconds_to_ms(profile.activate_seconds as f64 + 1.0)).await);
            item
        } else {
            fixture::park_clear_for_depot(&world, &sde, dest, source.fixture.ship).await;
            let point = world.ball(dest, source.fixture.ship).await.unwrap().pos;
            assert!(super::super::transition_fixture::place_stopped(&world, dest, source.fixture.ship, point).await,
                "the cyno source must be stationary at a collision-clear position");
            let name = effects_fixture::effect_name(&sde, EFFECT_CYNO_GENERATION);
            crate::services::effects::lifecycle::activate(&Identity::from_session(&source.client.session), &db, &world, &sde,
                Some(dest), source.client.notify_tx.clone(), source.fixture.account, source.module, &name, None, 0, |_| Ok(())).await.unwrap();
            assert!(world.after(dest, 1000).await);
            let owner = source.fixture.character;
            world.with(dest, move |s| s.balls().find(|b| b.type_id == family && b.owner_id == owner).map(|b| b.id)).await.flatten().unwrap()
        };
        let mut peers = Vec::new();
        let mut runs = Vec::new();
        for (client, peer) in owned.drain(..) { peers.push(Some(peer)); runs.push(Some(start(client).await)); }
        for (peer, f) in peers.iter_mut().zip(std::iter::once(&anchor).chain(travelers.iter())) { let _ = ordinary(peer.as_mut().unwrap(), f.account).await; }
        let all_ships: Vec<_> = std::iter::once(&anchor).chain(travelers.iter()).map(|f| f.ship).collect();
        let condition_before = world.with(origin, move |s| all_ships.into_iter().enumerate().map(|(index, ship)| {
            assert!(s.set_condition_fraction_mask(ship, 0b110, 0.5 + index as f64 * 0.1));
            s.combat_health_scalars(ship).unwrap().0
        }).collect::<Vec<_>>()).await.unwrap();
        let before: Vec<_> = {
            let mut values = Vec::new();
            for f in std::iter::once(&anchor).chain(travelers.iter()) { values.push(jump_timers::get(&db, f.character).await.unwrap().unwrap()); }
            values
        };
        let anchor_ship = anchor.ship;
        let expected_bill = world.with(origin, move |s| s.resident_fit(anchor_ship, |fit, _| {
            assert_eq!(fit.dogma.value(infinity_dogma::Key::Ship, ATTR_CONDUIT_PASSENGERS), 2.0, "fixture must retain a willing passenger beyond its effective quota");
            (distance * fit.dogma.value(infinity_dogma::Key::Ship, ATTR_CONDUIT_FUEL_AMOUNT)).trunc() as i64
        })).await.flatten().unwrap();
        let first = if industrial { field } else { source.fixture.character };
        let args = if industrial { vec![Value::Int(first), Value::Int(dest), Value::Int(field)] }
            else { vec![Value::Int(first), Value::Int(field), Value::Int(dest)] };
        let method = if industrial { "CmdGroupJumpToFleetDeployableBeacon" } else { "CmdGroupJumpToFleetModuleBeacon" };
        // Make the second selected original owner genuinely busy in its normal
        // relocation request, behind a real physical hull lock.
        let busy_ship = travelers[1].ship;
        let busy_hold = if outcome == Outcome::Busy { Some(world.lock_ship(busy_ship).await) } else { None };
        let busy_reply = if outcome == Outcome::Busy {
            let expected = world.online_session(travelers[1].character).unwrap();
            let position = world.ball(origin, busy_ship).await.unwrap().pos;
            let (reply, receipt) = oneshot::channel();
            assert!(crate::live_sessions::transport(travelers[1].account, crate::client::lifecycle::TransportRequest::Relocate {
                expected, destination: super::super::transport::Destination::Space { system: origin, position }, reply,
            }));
            tokio::time::timeout(std::time::Duration::from_secs(15), async {
                loop {
                    if world.with(origin, move |s| s.resident_fit(busy_ship, |fit, _| fit.cycle_cargo.held)).await.flatten() == Some(true) { break; }
                    tokio::task::yield_now().await;
                }
            }).await.expect("original owner never consumed the busy relocation");
            Some(receipt)
        } else { None };
        let config = crate::tests::database::test_database().to_pg_config().unwrap();
        let (mut connection, connection_driver) = config.connect(tokio_postgres::NoTls).await.unwrap();
        let driver = tokio::spawn(async move { let _ = connection_driver.await; });
        let tx = connection.transaction().await.unwrap();
        let blocker: i32 = tx.query_one("SELECT pg_backend_pid() AS pid", &[]).await.unwrap().get("pid");
        if outcome == Outcome::Cancel {
            tx.query_one("SELECT character_id FROM game.characters WHERE character_id=$1 FOR UPDATE", &[&anchor.character]).await.unwrap();
        }
        let mut anchor_events = Vec::new();
        let request = bound_request(peers[0].as_mut().unwrap(), anchor.account, origin, method, args, 91).await;
        let success = matches!(outcome, Outcome::Success | Outcome::Cancel | Outcome::Zero);
        if outcome == Outcome::Cancel {
            tokio::time::timeout(std::time::Duration::from_secs(20), async {
                loop {
                    let blocked: bool = db.query_one("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))) AS blocked", &[&blocker]).await.unwrap().get("blocked");
                    if blocked { break; }
                    tokio::task::yield_now().await;
                }
            }).await.expect("owned cohort worker never reached its real transaction");
            // This is the real CallerDropped path, not an aborted mock RPC.
            let (cancel, dropped, task) = runs[0].take().unwrap();
            drop(cancel);
            dropped.await.expect("original SessionRun was not dropped before worker release");
            drop(peers[1].take());
            tx.commit().await.unwrap();
            task.await.unwrap().unwrap();
            let (cancel, _, task) = runs[1].take().unwrap();
            drop(cancel);
            let _ = task.await.unwrap();
        } else {
            tx.commit().await.unwrap();
            let packet = response_observing(peers[0].as_mut().unwrap(), &request, |packet| record(packet, &mut anchor_events)).await;
            assert_eq!(packet.command, if success { cmd::CALL_RSP } else { cmd::ERRORRESPONSE }, "{packet:?}");
        }
        drop(connection);
        driver.await.unwrap();
        drop(busy_hold);
        if let Some(reply) = busy_reply { reply.await.unwrap().unwrap(); }
        for index in 0..5 {
            let f = if index == 0 { &anchor } else { &travelers[index - 1] };
            if !(outcome == Outcome::Cancel && index < 2) {
                let mut events = ordinary(peers[index].as_mut().unwrap(), f.account).await;
                if index == 0 { events.append(&mut anchor_events); }
                let traveled = success && (index == 0 || (outcome != Outcome::Zero && index < 3));
                if traveled {
                    assert!(events.iter().any(|name| name == "SessionChange"), "the original Client must send its committed session change");
                    let event = if index == 0 { "OnGroupJumpAnchorActivated" } else { "OnGroupJumpedPassenger" };
                    assert!(events.iter().any(|name| name == event));
                } else {
                    assert!(!events.iter().any(|name| name.starts_with("OnGroupJump")), "nonparticipants and refused cohorts receive no success");
                }
                let expected = if success && (index == 0 || (outcome != Outcome::Zero && index < 3)) { dest } else { origin };
                assert_eq!(world.online_session(f.character).unwrap().system_id, Some(expected));
                assert!(world.ball(expected, f.ship).await.is_some());
                let ship = f.ship;
                let health = world.with(expected, move |s| s.combat_health_scalars(ship).unwrap().0).await.unwrap();
                assert_eq!(&health[1..], &condition_before[index][1..], "each hull carries its own dirty condition");
                if index > 0 {
                    let (loaded, cargo) = world.with(expected, move |s| s.resident_fit(ship, |fit, _| (fit.loaded_seeds().to_vec(), fit.cycle_cargo.carry()))).await.flatten().unwrap();
                    assert!(loaded.iter().any(|seed| seed.type_id == Some(210) && seed.quantity == 3));
                    assert_eq!(cargo.iter().filter(|item| item.type_id == 210).map(|item| item.quantity).sum::<i64>(), 7);
                }
            }
            let traveled = success && (index == 0 || (outcome != Outcome::Zero && index < 3));
            let expected = if traveled { dest } else { origin };
            let timers = jump_timers::get(&db, f.character).await.unwrap().unwrap();
            if traveled {
                assert!(timers.activation > filetime_now());
                if index > 0 {
                    let multiplier = [0.25, 2.0][index - 1];
                    let seconds = (60.0 * (1.0 + distance * multiplier)).clamp(60.0, 1800.0).ceil() as i64;
                    assert_eq!(timers.activation - timers.updated, seconds * FILETIME_SECOND, "each passenger uses its own fatigue multiplier");
                }
            }
            else { assert_eq!(timers, before[index]); }
            let row = infinity_storage::dao::characters::selection::selected(&db, f.character, f.account).await.unwrap().unwrap();
            assert_eq!(row.solar_system_id, expected);
            let hull_location: i64 = db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&f.ship]).await.unwrap().get("location_id");
            assert_eq!(hull_location, expected, "every hull location commits with its character");
        }
        let fuel = infinity_service::items::load_items(&db, &sde, infinity_storage::dao::items::loading::ItemQuery::Location(anchor.ship)).await.unwrap();
        assert_eq!(stock - fuel.iter().filter(|i| i.type_id == isotope).map(|i| i.quantity).sum::<i64>(), if success { expected_bill } else { 0 });
        for (cancel, _, task) in runs.into_iter().flatten() { drop(cancel); task.await.unwrap().unwrap(); }
        drop(peers);
        // New logins select durable travel only after original supervisor cleanup.
        let cfg = Arc::new(infinity_config::Config::default());
        for f in std::iter::once(&anchor).chain(travelers.iter().take(if outcome == Outcome::Cancel { 1 } else { 0 })) {
            let (mut peer, run) = session(&db, &sde, &world, &cfg, f.account).await;
            let handle = tokio::spawn(run);
            select(&mut peer, f.account, f.character, 92).await;
            assert_eq!(world.online_session(f.character).unwrap().system_id, Some(if success { dest } else { origin }));
            drop(peer);
            handle.await.unwrap().unwrap();
        }
    }).await;
    fleets::lifecycle::leave(&world, anchor.character);
    for f in &travelers { fleets::lifecycle::leave(&world, f.character); }
    fleets::lifecycle::leave(&world, source.fixture.character);
    for f in travelers { fixture::cleanup_ship(&db, Some(&world), f).await.unwrap(); }
    fixture::cleanup_ship(&db, Some(&world), anchor).await.unwrap();
    if let Some(item) = deployed {
        world.remove_ball(dest, item).await;
        if !source.fixture.items.contains(&item) { source.fixture.items.push(item); }
    }
    effects_fixture::teardown(&db, source).await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn covert_module_conduit_original_owners_preserve_assets_and_optout() { scenario(false, Outcome::Success).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn industrial_deployable_conduit_original_owners_preserve_assets_and_optout() { scenario(true, Outcome::Success).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn conduit_transaction_fuel_refusal_releases_original_owners() { scenario(false, Outcome::Fuel).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn conduit_selected_busy_original_owner_aborts_whole_cohort() { scenario(false, Outcome::Busy).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn conduit_accepted_worker_survives_real_caller_and_passenger_socket_cancel() { scenario(false, Outcome::Cancel).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn conduit_zero_passengers_is_a_normal_anchor_jump() { scenario(false, Outcome::Zero).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn carrier_conduit_without_bridge_preserves_original_owners_assets_and_optout() { scenario(false, Outcome::CarrierSuccess).await; }
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn carrier_conduit_fuel_refusal_preserves_original_cohort_and_assets() { scenario(false, Outcome::CarrierFuel).await; }
