use super::*;
use infinity_core::{consts::{dogma::ATTR_FRIGATE_ESCAPE_BAY_CAPACITY, CATEGORY_IMPLANT, CATEGORY_SHIP, FLAG_CARGO, FLAG_BOOSTER, FLAG_HANGAR, FLAG_IMPLANT, GROUP_BOOSTER}, session::OnlineSession};
use infinity_service::values::keyval;
use {infinity_storage::dao::{characters::selection, items::{brain, creation, space_ships::FreeShip, transfers}}, crate::services::combat::damage::{apply_damage_guarded, DamageSource}};
use crate::tests::catch_scenario;
use crate::dao::items::parent_locks::tests::{character_before_items, wait_blocked};

mod body;
mod corpse;
mod drops;
mod nested_contents;
mod ship_stance;

/// Open a raw connection to the dedicated test database for cross-connection
/// lock barriers; each test spawns the connection driver itself.
async fn connection() -> tokio_postgres::Client {
    let cfg = crate::tests::database::test_database();
    let (client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move { connection.await.unwrap(); });
    client
}
pub(crate) async fn cleanup(db: &Db, fixture: crate::services::tests::fixture::Fixture, victims: &[i64]) {
    for ship in victims {
        crate::services::tests::fixture::cleanup_loss_debris(db, *ship, None).await.unwrap();
    }
    let kills: Vec<i64> = db.query("SELECT kill_id FROM game.killmails WHERE victim_id=$1 AND victim_item_id=ANY($2)", &[&fixture.character, &victims]).await.unwrap().iter().map(|row| row.get("kill_id")).collect();
    db.execute("DELETE FROM game.map_events WHERE source=$1 AND source_id=ANY($2)", &[&(infinity_storage::dao::map_telemetry::EventSource::Killmail as i16), &kills]).await.unwrap();
    for kill in &kills {
        let job = format!("{}:{kill}", crate::services::bounty::payout::KIND);
        db.execute("DELETE FROM game.jobs WHERE job_id=$1", &[&job]).await.unwrap();
    }
    db.execute("DELETE FROM game.bounty_payouts WHERE killmail_id=ANY($1)", &[&kills]).await.unwrap();
    db.execute("DELETE FROM game.notifications WHERE receiver_id=$1", &[&fixture.character]).await.unwrap();
    db.execute("DELETE FROM game.killmail_wars WHERE kill_id=ANY($1)", &[&kills]).await.unwrap();
    db.execute("DELETE FROM game.killmails WHERE kill_id=ANY($1)", &[&kills]).await.unwrap();
    db.execute("UPDATE game.characters SET ship_id=NULL WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    crate::services::tests::fixture::cleanup(db, fixture).await.unwrap();
}

fn resume_scenario(result: std::thread::Result<()>) {
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// Attach one live informed binding on observer client 1 to `ship` and drain
/// its initial delivery; `observer_ego(1)` then reports its desired ego.
async fn watch_loss(world: &World, system: i64, ship: i64) -> tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    world.observe(system, 1, ship, tx).await.unwrap();
    while rx.try_recv().is_ok() {}
    rx
}

/// Flatten pending scene deliveries into their Destiny events.
fn drain_destiny(rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>) -> Vec<Value> {
    let mut events = Vec::new();
    while let Ok(delivery) = rx.try_recv() {
        match delivery {
            crate::space::SceneDelivery::Destiny(batch) => events.extend(batch.events().iter().cloned()),
            crate::space::SceneDelivery::Notify { event, .. } => assert_eq!(event, "OnFleetStateChange"),
        }
    }
    events
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn headless_loss_publishes_capsule_and_committed_session() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let character = fixture.character;
    let mut victims = Vec::new();
    let result = catch_scenario(async {
    let system = sde.map.systems().next().unwrap().solar_system_id;
    // An escape-capable host with an empty bay still takes the capsule path.
    let hull = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SHIP) && t.type_id != TYPE_CAPSULE
        && t.attribute(ATTR_FRIGATE_ESCAPE_BAY_CAPACITY).is_some_and(|v| v > 0.0)).unwrap().type_id;
    let ship = creation::positioned(&db, hull, character, system, [1.0, 2.0, 3.0]).await.unwrap();
    victims.push(ship);
    let home = sde.map.stations().find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().station_id;
    db.execute("UPDATE game.characters SET station_id=NULL, home_station_id=$4, solar_system_id=$2, ship_id=$3 WHERE character_id=$1", &[&character, &system, &ship, &home]).await.unwrap();
    let world = World::new(db.clone(), sde.clone(), 0);
    let cfg = std::sync::Arc::new(infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).expect("CONFIG"));
    crate::services::tests::fixture::start_content_host(&cfg, &db, &sde, &world).await;
    world.system(system).await.unwrap();
    let row = FreeShip { item_id: ship, type_id: hull, owner_id: character, corporation_id: 1, alliance_id: -1, pos: [1.0, 2.0, 3.0] };
    assert_eq!(infinity_storage::dao::characters::npc_control::set(&db, character, fixture.account, Some(true)).await.unwrap(), Some(true));
    let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, character, 0.0).await.ok().unwrap();
    world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
    assert!(world.with(system, move |s| s.npc_target_ignored(ship)).await.unwrap());
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(character, tx.clone());
    world.set_online_session(character, Some(OnlineSession { corp_account_key: None, character_id: character, user_id: None, session_id: 1, ship_id: Some(ship), station_id: None, system_id: Some(system), corporation_id: Some(1), alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0 }));
    for invalid in [f64::NAN, f64::INFINITY] {
        let row = FreeShip { item_id: ship, type_id: hull, owner_id: character, corporation_id: 1, alliance_id: -1, pos: [1.0, 2.0, 3.0] };
        let mut prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, character, 0.0).await.ok().unwrap();
        prepared.ball.pos = [invalid, 0.0, 0.0];
        prepared.ball.old_pos = prepared.ball.pos;
        world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        assert!(apply_damage_guarded(&db, &world, system, ship, [0.0; 4], DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() }, true, |_| true).await.is_err());
        assert_eq!(selection::ship_id(&db, character).await.unwrap(), Some(ship));
    }
    let row = FreeShip { item_id: ship, type_id: hull, owner_id: character, corporation_id: 1, alliance_id: -1, pos: [1.0, 2.0, 3.0] };
    let fuel_type = sde.types.iter().find(|ty| ty.group_id == Some(infinity_core::consts::GROUP_ICE_PRODUCT)).unwrap().type_id;
    let fuel_stack = transfers::insert(&db, fuel_type, character, ship, infinity_core::consts::FLAG_CARGO, 5).await.unwrap();
    let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, character, 0.0).await.ok().unwrap();
    world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
    world.with(system, move |s| {
        let membership = s.combat_membership_generation(ship);
        s.consume_cargo(ship, character, membership, &[(fuel_type, 2)], &tx).unwrap();
    }).await.unwrap();
    assert_eq!(infinity_service::items::load_items(&db, &sde, infinity_storage::dao::items::loading::ItemQuery::Id(fuel_stack)).await.unwrap()[0].quantity, 5);
    let mut scene = watch_loss(&world, system, ship).await;
    let result = character_before_items(&db, character, &[ship], async {
        apply_damage_guarded(&db, &world, system, ship, [0.0; 4],
            DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() },
            true, |_| true).await.expect("forced loss service must commit")
            .expect("forced loss must admit the live victim")
    }).await;
    assert!(result.lethal);
    let blob: String = db.query_one("SELECT blob FROM game.killmails WHERE victim_item_id=$1", &[&ship]).await.unwrap().get("blob");
    assert_eq!(crate::services::tests::fixture::loss_report_quantities(&blob, true).get(&fuel_type), Some(&3),
        "loss disposition and report must exclude fuel already spent by the actor");
    let capsule = selection::ship_id(&db, character).await.unwrap().unwrap();
    assert_ne!(capsule, ship);
    assert_eq!(world.with(system, move |s| s.pilot_ball(character).map(|b| b.id)).await.flatten(), Some(capsule));
    assert!(world.with(system, move |s| s.npc_target_ignored(capsule)).await.unwrap());
    let session = world.online_session(character).unwrap();
    assert_eq!((session.ship_id, session.station_id, session.system_id), (Some(capsule), None, Some(system)));
    assert_eq!(db.query("SELECT item_id FROM game.items WHERE owner_id=$1 AND type_id=$2", &[&character, &TYPE_CAPSULE]).await.unwrap().len(), 1);
    world.with(system, move |s| crate::space::system::tests::events::publish_scene_prefix(s, crate::space::collision::enabled())).await.unwrap();
    assert_eq!(world.with(system, move |s| s.observer_ego(1)).await.flatten(), Some(capsule));
    let events = drain_destiny(&mut scene);
    let names: Vec<String> = events.iter().map(|v| v.items().unwrap()[1].items().unwrap()[0].as_text().unwrap().into_owned()).collect();
    let pos = |n: &str| names.iter().position(|v| v.as_str() == n).unwrap_or_else(|| panic!("missing {n} event"));
    assert!(pos("TerminalPlayDestructionEffect") < pos("RemoveBalls") && pos("RemoveBalls") < pos("AddBalls"),
        "terminal, removal and successor Add in order: {names:?}");
    // Debris and the successor can share an Add or arrive in separate Adds.
    // Identify the successor by its slim, not by the first added entity.
    let successor_add = events.iter().zip(&names).position(|(event, name)| {
        name == "AddBalls" && event.items().unwrap()[1].items().unwrap()[1].items().unwrap()[0]
            .items().unwrap()[1].items().unwrap().iter().any(|slim|
                infinity_service::values::value_field(slim, "itemID").unwrap().as_int() == Some(capsule))
    }).expect("missing capsule successor AddBalls");
    assert!(pos("TerminalPlayDestructionEffect") < pos("RemoveBalls") && pos("RemoveBalls") < successor_add,
        "terminal, removal and capsule successor Add in order: {names:?}");
    world.remove_ball(system, capsule).await;
    world.unregister_pilot_generation(character, None);
    let headless_ship = creation::positioned(&db, hull, character, system, [1.0, 2.0, 3.0]).await.unwrap();
    victims.push(headless_ship);
    selection::set_ship(&db, character, headless_ship).await.unwrap();
    let row = FreeShip { item_id: headless_ship, type_id: hull, owner_id: character, corporation_id: 1, alliance_id: -1, pos: [1.0, 2.0, 3.0] };
    let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, character, 0.0).await.ok().unwrap();
    world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
    assert!(apply_damage_guarded(&db, &world, system, headless_ship, [0.0; 4], DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() }, true, |_| true).await.ok().unwrap().unwrap().lethal);
    let headless_capsule = selection::ship_id(&db, character).await.unwrap().unwrap();
    assert_ne!(headless_capsule, headless_ship);
    assert_eq!(world.with(system, move |s| s.pilot_ball(character).map(|b| b.id)).await.flatten(), Some(headless_capsule));
    world.remove_ball(system, headless_capsule).await;
    }).await;
    cleanup(&db, fixture, &victims).await;
    resume_scenario(result);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn stale_reservation_refreshes_session_without_replacing_actor() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let character = fixture.character;
    let mut victims = Vec::new();
    let result = catch_scenario(async {
    let system = sde.map.systems().next().unwrap().solar_system_id;
    let ship = creation::positioned(&db, TYPE_CAPSULE, character, system, [0.0; 3]).await.unwrap();
    victims.push(ship);
    let world = World::new(db.clone(), sde.clone(), 0);
    world.system(system).await.unwrap();
    let capsule = creation::positioned(&db, TYPE_CAPSULE, character, system, [1.0; 3]).await.unwrap();
    victims.push(capsule);
    let row = FreeShip { item_id: ship, type_id: TYPE_CAPSULE, owner_id: character, corporation_id: 1, alliance_id: -1, pos: [0.0; 3] };
    let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, character, 0.0).await.ok().unwrap();
    let (token, generation) = world.with(system, move |s| { prepared.install(s, |s, ball| s.add_ship(ball)); let snapshot = s.apply_damage(ship, [0.0; 4], DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() }, true).unwrap().unwrap().first_lethal.unwrap(); (snapshot.token, snapshot.generation) }).await.unwrap();
    let replacement_ball = crate::services::ship::balls::piloted(&db, sde.clone(), &row, character, 0.0).await.ok().unwrap();
    world.with(system, move |s| replacement_ball.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(character, tx);
    world.set_online_session(character, Some(OnlineSession { corp_account_key: None, character_id: character, user_id: None, session_id: 1, ship_id: Some(ship), station_id: None, system_id: Some(system), corporation_id: Some(1), alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0 }));
    let expected = world.online_session(character);
    let mut scene = watch_loss(&world, system, ship).await;
    selection::set_ship(&db, character, capsule).await.unwrap();
    let mut replacement = expected.clone().unwrap();
    replacement.session_id += 1;
    let (replacement_tx, _replacement_rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(character, replacement_tx);
    world.set_online_session(character, Some(replacement.clone()));
    let identity = Identity { char_id: character, corp_id: 1, ship_id: Some(ship), station_id: None, system_id: Some(system) };
    assert!(!publish_loss(&identity, &db, &world, &sde, LossOutcome { replacement_ship: capsule, destination: LossDestination::Space, position: [1.0; 3] }, token, generation, None).await.ok().unwrap());
    assert_eq!(world.online_session(character), Some(replacement.clone()));
    assert!(!publish_loss(&identity, &db, &world, &sde, LossOutcome { replacement_ship: capsule, destination: LossDestination::Space, position: [1.0; 3] }, token, generation, expected.clone()).await.ok().unwrap());
    assert_eq!(world.online_session(character), Some(replacement));
    assert_eq!(selection::ship_id(&db, character).await.unwrap(), Some(capsule));
    assert_eq!(world.with(system, move |s| s.pilot_ball(character).map(|b| b.id)).await.flatten(), Some(ship));
    assert!(world.ball(system, capsule).await.is_none());
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(character, tx);
    world.set_online_session(character, expected.clone());
    assert!(!publish_loss(&identity, &db, &world, &sde, LossOutcome { replacement_ship: capsule, destination: LossDestination::Space, position: [1.0; 3] }, token, generation, expected).await.ok().unwrap());
    assert_eq!(world.online_session(character).unwrap().ship_id, Some(capsule));
    assert_eq!(world.with(system, move |s| s.pilot_ball(character).map(|b| b.id)).await.flatten(), Some(ship));
    assert!(world.ball(system, capsule).await.is_none());
    assert_eq!(world.with(system, move |s| s.observer_ego(1)).await.flatten(), Some(ship));
    assert!(drain_destiny(&mut scene).is_empty(), "refused publishes never touched the live binding");
    let prepared = crate::services::ship::balls::selected(&identity, &db, &world, &sde, Some(system), None, capsule, [1.0; 3]).await.ok().unwrap();
    world.with(system, move |s| { s.remove_ball(ship); prepared.install(s, |s, ball| s.add_ship(ball)); }).await.unwrap();
    assert_eq!(world.with(system, move |s| s.pilot_ball(character).map(|b| b.id)).await.flatten(), Some(capsule));
    let station = sde.map.stations().find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()).unwrap();
    let home = (station.station_id, station.solar_system_id.unwrap(), station.constellation_id.unwrap(), station.region_id.unwrap());
    let docked = creation::rookie_ship(&db, TYPE_CAPSULE, character, home.0, FLAG_HANGAR).await.unwrap();
    let expected = world.online_session(character);
    let current = infinity_storage::dao::characters::ship::current(&db, character).await.unwrap().unwrap();
    assert!(infinity_storage::dao::characters::ship::set_medical_destination(&db, character, current.ship.unwrap(), current.station, current.system.unwrap(), docked, Some(home.0), home.1, home.2, home.3).await.unwrap());
    let (token, generation) = world.with(system, move |s| { let snapshot = s.apply_damage(capsule, [0.0; 4], DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() }, true).unwrap().unwrap().first_lethal.unwrap(); (snapshot.token, snapshot.generation) }).await.unwrap();
    let capsule_identity = Identity { ship_id: Some(capsule), ..identity };
    assert!(publish_loss(&capsule_identity, &db, &world, &sde, LossOutcome { replacement_ship: docked, destination: LossDestination::Home(infinity_social::character::home_station::resolve(&sde, home.0).unwrap()), position: [1.0; 3] }, token, generation, expected).await.ok().unwrap());
    let session = world.online_session(character).unwrap();
    assert_eq!((session.ship_id, session.station_id, session.system_id), (Some(docked), Some(home.0), Some(home.1)));
    assert!(world.with(system, move |s| s.pilot_ball(character).is_none() && !s.contains(docked)).await.unwrap());
    let mut replacement = session.clone();
    replacement.session_id += 1;
    let (replacement_tx, _replacement_rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(character, replacement_tx);
    world.set_online_session(character, Some(replacement.clone()));
    let mut stale = session.clone();
    stale.ship_id = Some(ship);
    assert!(!world.replace_online_session(character, Some(&session), Some(stale)));
    assert_eq!(world.online_session(character), Some(replacement));
    world.unregister_pilot_generation(character, None);
    }).await;
    cleanup(&db, fixture, &victims).await;
    resume_scenario(result);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn committed_loss_reconciliation_publishes_existing_replacement() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let character = fixture.character;
    let mut victims = Vec::new();
    let result = catch_scenario(async {
    let system = sde.map.systems().next().unwrap().solar_system_id;
    let world = World::new(db.clone(), sde.clone(), 0);
    let cfg = std::sync::Arc::new(infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).expect("CONFIG"));
    crate::services::tests::fixture::start_content_host(&cfg, &db, &sde, &world).await;
    world.system(system).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(character, tx);
    for capsule in [false, true] {
        let hull = if capsule { TYPE_CAPSULE } else { sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SHIP) && t.type_id != TYPE_CAPSULE && t.attribute(ATTR_FRIGATE_ESCAPE_BAY_CAPACITY).is_some_and(|v| v > 0.0) && t.group_id.is_some_and(|g| sde.repairable_ship.enters_recovery(t.type_id, g, CATEGORY_SHIP) && !sde.repairable_ship.unrepairable(CATEGORY_SHIP, g, t.type_id))).unwrap().type_id };
        let ship = creation::positioned(&db, hull, character, system, [1.0; 3]).await.unwrap();
        victims.push(ship);
        db.execute("UPDATE game.characters SET home_station_id=$2, station_id=NULL, solar_system_id=$3, ship_id=$4 WHERE character_id=$1",
            &[&character, &sde.map.stations().find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().station_id, &system, &ship]).await.unwrap();
        // The capsule iteration dies with a real unprotected active implant.
        let mut lost_implant = None;
        if capsule {
            let kind = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_IMPLANT) && t.group_id != Some(GROUP_BOOSTER)).unwrap().type_id;
            let item = transfers::insert(&db, kind, character, character, FLAG_IMPLANT, 1).await.unwrap();
            db.execute("UPDATE game.items SET singleton=true, brain_slot=1 WHERE item_id=$1", &[&item]).await.unwrap();
            lost_implant = Some((item, kind));
        }
        let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &FreeShip { item_id: ship, type_id: hull, owner_id: character, corporation_id: 1, alliance_id: -1, pos: [1.0; 3] }, character, 0.0).await.ok().unwrap();
        world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        world.set_online_session(character, Some(OnlineSession { corp_account_key: None, character_id: character, user_id: None, session_id: 1, ship_id: Some(ship), station_id: None, system_id: Some(system), corporation_id: Some(1), alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0 }));
        let mut scene = if capsule { None } else { Some(watch_loss(&world, system, ship).await) };
        let _market = infinity_economy::market::lock().await;
        let fences = if capsule { Some(crate::services::effects::online::capture_online_fences(&world, &[character]).await) } else { None };
        let mut gate_systems = vec![system];
        if let Some(fences) = &fences { gate_systems.extend(fences.systems()); }
        gate_systems.sort_unstable();
        gate_systems.dedup();
        let mut _gates = Vec::with_capacity(gate_systems.len());
        for id in gate_systems { _gates.push(world.lock_condition_snapshot(id).await.unwrap()); }
        let snapshot = world.with(system, move |s| s.apply_damage(ship, [0.0; 4], DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() }, true).unwrap().unwrap().first_lethal.unwrap()).await.unwrap();
        let pending = Arc::new(facts::PlayerLossContext::new(None, [0.0; 3]));
        *infinity_core::poison::lock_or_exit(pending.rights.lock()) = Some(snapshot.loot_rights);
        assert!(world.with(system, { let (pending, token, generation) = (pending.clone(), snapshot.token, snapshot.generation); move |s| s.install_player_loss_context(ship, token, generation, pending) }).await.unwrap());
        let input = LossInput { position: snapshot.position, source: snapshot.source.clone(), lethal_at: snapshot.lethal_at, contributions: snapshot.contributions.clone(), victim: snapshot.victim, context: snapshot.victim_context, conflict: snapshot.conflict, pending, recloner: snapshot.recloner.clone() };
        input.pending.prepare_killmarks(&input, &sde, false).unwrap();
        let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| { let (sde, input, fences) = (sde.clone(), input.clone(), fences.clone());
            Box::pin(async move {
                let identity = Identity { char_id: character, corp_id: 1, ship_id: Some(ship), station_id: None, system_id: Some(system) };
                let prepared = prepare_player_loss(tx, &sde, &identity, &input, fences.as_ref(), &Default::default(), outbox, None).await?.expect("piloted loss must prepare");
                destroy_ship_in_transaction(tx, outbox, &identity, &sde, &input, prepared, fences.as_ref(), &[], &[]).await
            })
        }, |_value, _| async move { Err::<(), _>(infinity_service::call::CallError::Internal(anyhow::anyhow!("publication failed"))) }).await;
        assert!(matches!(&result, Err(CallError::Internal(error)) if error.to_string() == "publication failed"), "{result:?}");
        let outcome = input.pending.prepared.lock().unwrap().clone().unwrap().outcome;
        let debris = infinity_storage::dao::items::persistent_debris::by_source(&db, ship).await.unwrap().unwrap();
        if capsule {
            assert_eq!(debris.kind, infinity_storage::dao::items::persistent_debris::DebrisKind::Corpse);
            assert_eq!(input.pending.expected_physical.lock().unwrap().as_ref().unwrap().debris.unwrap().root, debris.root);
        }
        drop(_gates);
        drop(_market);
        let frozen = input.pending.recovery_source.lock().unwrap().clone().unwrap();
        if infinity_storage::dao::repairable_ship::source_proof(&db, &frozen).await.unwrap().group.is_some() {
        db.execute("UPDATE game.items SET x=2 WHERE item_id=$1", &[&ship]).await.unwrap();
        crate::services::combat::damage::reconcile_pending_loss(db.clone(), world.clone(), system, ship, snapshot.clone()).await;
        assert_eq!(*input.pending.recovery_source.lock().unwrap(), Some(frozen.clone()));
        assert_eq!(selection::ship_id(&db, character).await.unwrap(), Some(outcome.replacement_ship));
        db.execute("UPDATE game.items SET x=$2 WHERE item_id=$1", &[&ship, &frozen.shape.x]).await.unwrap();
        }
        crate::services::combat::damage::reconcile_pending_loss(db.clone(), world.clone(), system, ship, snapshot.clone()).await;
        if let Some(destiny) = &mut scene {
            world.with(system, move |s| crate::space::system::tests::events::publish_scene_prefix(s, crate::space::collision::enabled())).await.unwrap();
            assert_eq!(world.with(system, move |s| s.observer_ego(1)).await.flatten(), Some(outcome.replacement_ship));
            let events = drain_destiny(destiny);
            let added = events.iter()
                .filter(|v| v.items().unwrap()[1].items().unwrap()[0].as_text().as_deref() == Some("AddBalls"))
                .flat_map(|v| v.items().unwrap()[1].items().unwrap()[1].items().unwrap()[0].items().unwrap()[1].items().unwrap())
                .filter(|slim| infinity_service::values::value_field(slim, "itemID").unwrap().as_int() == Some(outcome.replacement_ship))
                .count();
            assert_eq!(added, 1, "the replacement is published exactly once alongside debris");
        }
        let receipt = input.pending.prepared.lock().unwrap().clone().unwrap().outcome;
        assert_eq!((receipt.replacement_ship, receipt.home_projection(), receipt.position), (outcome.replacement_ship, outcome.home_projection(), outcome.position));
        let notices: Vec<(String, Vec<Value>)> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let expected: Vec<Value> = [Value::Int(ship), Value::Float(outcome.position[0]), Value::Float(outcome.position[1]), Value::Float(outcome.position[2]), Value::Int(outcome.replacement_ship)].into_iter().chain(outcome.home_projection().iter().flat_map(|h| [h.0, h.1, h.2, h.3].map(Value::Int))).collect();
        assert_eq!(notices.iter().filter(|(n, _)| n == "__ship_destroyed").map(|(_, a)| a).collect::<Vec<_>>(), vec![&expected]);
        let names: Vec<&str> = notices.iter().map(|(n, _)| n.as_str()).collect();
        if let Some((item, kind)) = lost_implant {
            // The committed body's refresh replays once, after the session
            // change; nothing is deleted or settled a second time.
            assert_eq!(names, ["__ship_destroyed", "OnCloneDestruction", "OnServerImplantsChanged", "OnSkillForcedRefresh", crate::client::BRAIN_REFRESH, "OnModuleAttributeChanges"]);
            assert!(brain::get(&db, character, item).await.unwrap().is_none());
            let blob: String = db.query_one("SELECT blob FROM game.killmails WHERE victim_item_id=$1", &[&ship]).await.unwrap().get("blob");
            assert!(blob.contains(&format!("t={kind} f={FLAG_IMPLANT}")));
            assert!(db.query("SELECT 1 FROM game.wallet_journal WHERE account_id IN (SELECT account_id FROM game.wallet_accounts WHERE owner_id=$1)", &[&character]).await.unwrap().is_empty());
        } else {
            assert_eq!(names, ["__ship_destroyed", "OnModuleAttributeChanges"]);
        }
        assert_eq!(crate::db::outbox::tests::events(&db, "LossSettled", character).await.iter().filter(|event| matches!(event, GameEvent::LossSettled { victim, .. } if victim.item_id == ship)).count(), 1);
        assert_eq!(selection::ship_id(&db, character).await.unwrap(), Some(outcome.replacement_ship));
        assert!(world.ball(system, ship).await.is_none());
        assert_eq!(world.with(system, move |s| s.pilot_ball(character).map(|b| b.id)).await.flatten(), outcome.home_projection().is_none().then_some(outcome.replacement_ship));
        crate::services::combat::damage::reconcile_pending_loss(db.clone(), world.clone(), system, ship, snapshot).await;
        if capsule {
            assert_eq!(infinity_storage::dao::items::persistent_debris::by_source(&db, ship).await.unwrap().unwrap().root, debris.root);
            assert!(world.ball(system, debris.root).await.is_some());
        }
        assert_eq!(selection::ship_id(&db, character).await.unwrap(), Some(outcome.replacement_ship));
        assert!(rx.try_recv().is_err());
        if let Some(destiny) = &mut scene {
            world.with(system, move |s| crate::space::system::tests::events::publish_scene_prefix(s, crate::space::collision::enabled())).await.unwrap();
            assert!(!drain_destiny(destiny).iter().any(|v| v.items().unwrap()[1].items().unwrap()[0].as_text().as_deref() == Some("AddBalls")),
                "a repeated reconcile replays no successor Add");
        }
        if outcome.home_projection().is_none() { world.remove_ball(system, outcome.replacement_ship).await; }
    }
    world.unregister_pilot_generation(character, None);
    }).await;
    cleanup(&db, fixture, &victims).await;
    resume_scenario(result);
}

/// One mapped capsule dies beside a live same-fleet recloner. The production
/// loss transaction spends the carrier's fuel once, places the replacement,
/// and records the original protection deadline.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn mapped_capsule_loss_spends_carrier_fuel_once_and_records_the_arrival() {

    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let world = World::new(db.clone(), sde.clone(), 1);
    let cfg = std::sync::Arc::new(infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).expect("CONFIG"));
    crate::services::tests::fixture::start_content_host(&cfg, &db, &sde, &world).await;
    let victim = crate::services::tests::fixture::create(&db).await.unwrap();
    let captain = crate::services::tests::fixture::create(&db).await.unwrap();
    let mut victims = Vec::new();
    let system = sde.map.systems().find(|row| row.constellation_id.is_some() && row.region_id.is_some()).expect("SDE system").solar_system_id;
    world.system(system).await.unwrap();
    let module_type = sde.types.iter().find(|ty| ty.published == Some(true) && ty.effects().iter().any(|effect| effect.effect_id == infinity_core::consts::dogma::EFFECT_CLONE_RESPAWN_BAY)).expect("published recloner module").type_id;
    let module_data = sde.types.get(module_type).expect("recloner module");
    let restricted = |name: &dyn Fn(i32) -> String| (1..).map_while(|index| sde.dogma.attributes_by_name(&name(index)).next()).filter_map(|attribute| module_data.attribute(attribute.attribute_id)).map(|value| value as i32).filter(|value| *value > 0).collect::<Vec<_>>();
    let (groups, types) = (restricted(&|index| format!("canFitShipGroup{index:02}")), restricted(&|index| format!("canFitShipType{index}")));
    let hull = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_SHIP) && ty.type_id != TYPE_CAPSULE && (groups.is_empty() && types.is_empty() || groups.contains(&ty.group_id.unwrap_or(0)) || types.contains(&ty.type_id))).expect("published compatible carrier").type_id;
    let fuel = sde.types.iter().find(|ty| ty.group_id == Some(infinity_core::consts::GROUP_ICE_PRODUCT)).expect("fuel type").type_id;
    let flag = crate::services::effects::fitting::rack(&sde.types, module_type).map(|(_, _, first)| first).expect("recloner rack");
    let carrier = creation::positioned(&db, hull, captain.character, system, [0.0; 3]).await.unwrap();
    let capsule = creation::positioned(&db, TYPE_CAPSULE, victim.character, system, [100.0, 0.0, 0.0]).await.unwrap();
    victims.push(capsule);
    let login = crate::handshake::Login { user_id: captain.account, user_name: "captain".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
    let (_listener, _peer, mut captain_client) = crate::services::tests::connected_client(db.clone(), sde.clone(), world.clone(), cfg.clone(), login).await;
    let victim_login = crate::handshake::Login { user_id: victim.account, user_name: "victim".into(), role: 0, client_id: 2, session_id: 2, language_id: "EN".into() };
    let (_victim_listener, _victim_peer, mut victim_client) = crate::services::tests::connected_client(db.clone(), sde.clone(), world.clone(), cfg, victim_login).await;
    let (captain_tx, mut captain_rx) = tokio::sync::mpsc::unbounded_channel();
    captain_client.notify_tx = captain_tx.clone();
    world.register_pilot(captain.character, captain_tx);
    let (victim_tx, _victim_rx) = tokio::sync::mpsc::unbounded_channel();
    victim_client.notify_tx = victim_tx.clone();
    world.register_pilot(victim.character, victim_tx);
    let mut fleet_id = 0;
    let mut replacement = 0;
    let result = catch_scenario(async {
        let module = transfers::insert(&db, module_type, captain.character, carrier, flag, 1).await.unwrap();
        db.execute("UPDATE game.items SET singleton=true, online=true WHERE item_id=$1", &[&module]).await.unwrap();
        db.execute("INSERT INTO game.item_attributes (item_id, attribute_id, value) VALUES ($1,$2,1)", &[&module, &infinity_core::consts::dogma::recloner::ATTR_RECLONER_FUEL_QUANTITY]).await.unwrap();
        db.execute("INSERT INTO game.item_attributes (item_id, attribute_id, value) VALUES ($1,$2,$3)", &[&carrier, &infinity_core::consts::dogma::recloner::ATTR_RECLONER_FUEL_TYPE, &f64::from(fuel)]).await.unwrap();
        let stack = transfers::insert(&db, fuel, captain.character, carrier, FLAG_CARGO, 2).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=NULL, solar_system_id=$2, ship_id=$3 WHERE character_id=$1", &[&captain.character, &system, &carrier]).await.unwrap();
        let mapper = transfers::insert(&db, infinity_core::consts::TYPE_RECLONER_MAPPER, victim.character, victim.character, FLAG_BOOSTER, 1).await.unwrap();
        db.execute("UPDATE game.items SET singleton=true, brain_activated_at=$2, brain_expires_at=$3 WHERE item_id=$1", &[&mapper, &1_i64, &(infinity_core::time::filetime_now() + 60 * infinity_core::consts::FILETIME_SECOND)]).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=NULL, solar_system_id=$2, ship_id=$3 WHERE character_id=$1", &[&victim.character, &system, &capsule]).await.unwrap();
        let _captain_binding = world.bind_pilot(captain.character, captain_client.notify_tx.clone(), None, None).unwrap();
        let _victim_binding = world.bind_pilot(victim.character, victim_client.notify_tx.clone(), None, None).unwrap();
        for (character, ship, type_id, pos) in [(captain.character, carrier, hull, [0.0; 3]), (victim.character, capsule, TYPE_CAPSULE, [100.0, 0.0, 0.0])] {
            let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &FreeShip { item_id: ship, type_id, owner_id: character, corporation_id: 1, alliance_id: -1, pos }, character, 0.0).await.unwrap();
            world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        }
        captain_client.session.apply(vec![("charid", marshal::Value::Int(captain.character)), ("shipid", marshal::Value::Int(carrier)), ("solarsystemid", marshal::Value::Int(system)), ("solarsystemid2", marshal::Value::Int(system)), ("corpid", marshal::Value::Int(1))]);
        world.set_online_session(captain.character, infinity_core::session::OnlineSession::from_session(&captain_client.session));
        let required = [module_type, hull].into_iter().flat_map(|type_id| infinity_social::skills::requirements::requirements(&sde, type_id)).fold(std::collections::BTreeMap::new(), |mut skills, (skill, level)| { skills.entry(skill).and_modify(|current: &mut i32| *current = (*current).max(level)).or_insert(level); skills });
        crate::services::skills::gm::apply(&mut captain_client, captain.character, infinity_social::skills::gm::Change::Set(required.into_iter().collect())).await.unwrap();
        let create = infinity_service::call::Call { request: None, service: "fleetObjectHandler", method: "CreateFleet", args: &[], kwargs: &marshal::Value::None, bound: false, bind_params: None };
        crate::services::dispatch(&mut captain_client, &create).await.unwrap();
        fleet_id = captain_client.bound.values().find_map(|(service, value)| (service == "fleetObjectHandler").then(|| value.as_int()).flatten()).unwrap();
        let fleet_bind = marshal::Value::Int(fleet_id);
        let init = infinity_service::call::Call { request: None, service: "fleetObjectHandler", method: "Init", args: &[], kwargs: &marshal::Value::None, bound: true, bind_params: Some(&fleet_bind) };
        crate::services::dispatch(&mut captain_client, &init).await.unwrap();
        victim_client.session.apply(vec![("charid", marshal::Value::Int(victim.character)), ("shipid", marshal::Value::Int(capsule)), ("solarsystemid", marshal::Value::Int(system)), ("solarsystemid2", marshal::Value::Int(system)), ("corpid", marshal::Value::Int(1))]);
        world.set_online_session(victim.character, infinity_core::session::OnlineSession::from_session(&victim_client.session));
        let invite = infinity_service::call::Call { request: None, service: "fleetObjectHandler", method: "Invite", args: &[marshal::Value::Int(victim.character), marshal::Value::None, marshal::Value::None, marshal::Value::None], kwargs: &marshal::Value::None, bound: true, bind_params: Some(&fleet_bind) };
        crate::services::dispatch(&mut captain_client, &invite).await.unwrap();
        let accept = infinity_service::call::Call { request: None, service: "fleetObjectHandler", method: "AcceptInvite", args: &[marshal::Value::Int(i64::from(TYPE_CAPSULE))], kwargs: &marshal::Value::None, bound: true, bind_params: Some(&fleet_bind) };
        crate::services::dispatch(&mut victim_client, &accept).await.unwrap();
        while captain_rx.try_recv().is_ok() {}
        let effect_name = sde.dogma.effect(infinity_core::consts::dogma::EFFECT_CLONE_RESPAWN_BAY).and_then(|effect| effect.name.clone()).expect("recloner effect name");
        let activate = infinity_service::call::Call { request: None, service: "dogmaIM", method: "Activate", args: &[marshal::Value::Int(module), marshal::Value::str(&effect_name), marshal::Value::None, marshal::Value::Int(1)], kwargs: &marshal::Value::None, bound: true, bind_params: None };
        crate::services::dogma::dispatch(&mut captain_client, &activate).await.unwrap();
        let active = keyval([("solarsystemID", marshal::Value::Int(system)), ("extraClientState", keyval([("characterID", marshal::Value::Int(captain.character))]))]);
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                if captain_rx.try_recv().ok().is_some_and(|(event, args)| event == "OnFleetRespawnPointsUpdate" && matches!(args.first(), Some(marshal::Value::List(points)) if points.contains(&active))) { break; }
                assert!(world.after(system, 20).await, "system actor stopped before the recloner facility was accepted");
            }
        }).await.expect("accepted activation publishes the recloner facility");
        let expected = world.online_session(victim.character);
        let snapshot = world.with(system, move |s| s.apply_damage(capsule, [0.0; 4], DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() }, true).unwrap().unwrap().first_lethal.unwrap()).await.unwrap();
        let pending = Arc::new(facts::PlayerLossContext::new(None, [0.0; 3]));
        *infinity_core::poison::lock_or_exit(pending.rights.lock()) = Some(snapshot.loot_rights);
        let (loss_token, loss_generation, recloner) = (snapshot.token, snapshot.generation, snapshot.recloner.clone());
        assert!(world.with(system, { let pending = pending.clone(); move |s| s.install_player_loss_context(capsule, loss_token, loss_generation, pending) }).await.unwrap());
        let input = LossInput { position: snapshot.position, source: snapshot.source.clone(), lethal_at: snapshot.lethal_at, contributions: snapshot.contributions.clone(), victim: snapshot.victim, context: snapshot.victim_context, conflict: snapshot.conflict, pending, recloner };
        input.pending.prepare_killmarks(&input, &sde, false).unwrap();
        let fences = crate::services::effects::online::capture_online_fences(&world, &[victim.character, captain.character]).await;
        let identity = Identity { char_id: victim.character, corp_id: 1, ship_id: Some(capsule), station_id: None, system_id: Some(system) };
        let outcome = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
            let (sde, input, fences, identity) = (sde.clone(), input.clone(), fences.clone(), identity);
            Box::pin(async move {
                let prepared = prepare_player_loss(tx, &sde, &identity, &input, Some(&fences), &Default::default(), outbox, None).await?.expect("mapped loss prepares");
                let (outcome, _standing) = destroy_ship_in_transaction(tx, outbox, &identity, &sde, &input, prepared, Some(&fences), &[], &[]).await?;
                outcome.ok_or_else(|| infinity_service::call::CallError::Internal(anyhow::anyhow!("mapped loss missing outcome")))
            })
        }, {
            let world = world.clone();
            |value, outbox| async move {
            crate::services::effects::online::dispatch_changed_world((), outbox, &world)?;
            Ok(value)
        } }).await.expect("mapped loss commits");
        assert!(publish_loss(&identity, &db, &world, &sde, outcome.clone(), snapshot.token, snapshot.generation, expected).await.unwrap());
        replacement = outcome.replacement_ship;
        let arrival = infinity_storage::dao::characters::clones::current_arrival(&db, victim.character).await.unwrap().expect("arrival receipt");
        assert_eq!((arrival.capsule_id, arrival.carrier_ship_id, arrival.x, arrival.y, arrival.z), (outcome.replacement_ship, carrier, outcome.position[0], outcome.position[1], outcome.position[2]));
        assert_eq!(selection::ship_id(&db, victim.character).await.unwrap(), Some(outcome.replacement_ship));
        assert!(matches!(arrival.kind, infinity_storage::dao::characters::clones::ArrivalKind::Recloner { protection_until, consumed: false, action: None } if protection_until == input.pending.arrival_at + infinity_core::consts::RECLONER_ARRIVAL_PROTECTION));
        let left: i64 = db.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&stack]).await.unwrap().get("quantity");
        assert_eq!(left, 1, "the winning carrier spends one fuel unit");
        crate::services::combat::damage::reconcile_pending_loss(db.clone(), world.clone(), system, capsule, snapshot).await;
        let after: i64 = db.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&stack]).await.unwrap().get("quantity");
        assert_eq!(after, 1, "the repeated reconcile spends no second fuel unit");
        assert_eq!(selection::ship_id(&db, victim.character).await.unwrap(), Some(outcome.replacement_ship));
    }).await;
    let mut leave = Ok(());
    let leave_bind = marshal::Value::Int(fleet_id);
    for client in [&mut captain_client, &mut victim_client] {
        let call = infinity_service::call::Call { request: None, service: "fleetObjectHandler", method: "LeaveFleet", args: &[], kwargs: &marshal::Value::None, bound: true, bind_params: Some(&leave_bind) };
        if let Some(Err(error)) = crate::services::fleets::dispatch(client, &call).await { leave = Err(error); }
    }
    world.remove_ball(system, carrier).await;
    world.remove_ball(system, capsule).await;
    if replacement != 0 { world.remove_ball(system, replacement).await; }
    world.unregister_pilot_generation(captain.character, None);
    world.unregister_pilot_generation(victim.character, None);
    cleanup(&db, victim, &victims).await;
    crate::services::tests::fixture::cleanup(&db, captain).await.unwrap();
    resume_scenario(result);
    leave.unwrap();
}
