//! Real station departures, committed GM mutations, NPC targeting and cleanup.
use super::*;
use crate::{client::Client, db::Db, services::{ship, slash::tests::support::{register_online, rpc}, tests::fixture}};
use infinity_core::{consts::{CATEGORY_SHIP, GROUP_CAPSULE, GM_ROLES, dogma::ATTR_STRUCTURE_HP}, session::OnlineSession};
use infinity_service::{call::{Call, CallResult}, identity::Identity};

type Notices = tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>;

async fn setup() -> (Db, fixture::ShipFixture, Client, tokio::net::TcpStream, Notices, i64, i64) {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let station = sde.map.stations().find(|station| station.solar_system_id.is_some_and(|system|
        rules::empire(&sde, system).is_some()) && sde.map.celestial(station.station_id).is_some()).unwrap();
    let (station, system) = (station.station_id, station.solar_system_id.unwrap());
    // A durable, high-HP hull lets ordinary officer weapons actually target/fire
    // without turning a cleanup scenario into a player-loss fixture.
    let hull = sde.types.iter().filter(|kind| kind.category_id == Some(CATEGORY_SHIP)
        && kind.group_id != Some(GROUP_CAPSULE) && kind.published == Some(true))
        .max_by(|a, b| a.attribute(ATTR_STRUCTURE_HP).unwrap_or(0.0).total_cmp(&b.attribute(ATTR_STRUCTURE_HP).unwrap_or(0.0)))
        .unwrap().type_id;
    let f = fixture::create_ship(&db, hull, fixture::ShipLocation::Docked { station }, &[]).await.unwrap();
    db.execute("UPDATE game.items SET flag_id=$2 WHERE item_id=$1", &[&f.ship, &infinity_core::consts::FLAG_HANGAR]).await.unwrap();
    let location = sde.map.system(system).unwrap();
    infinity_storage::dao::characters::ship::location(&db, f.character, system, location.constellation_id.unwrap(), location.region_id.unwrap()).await.unwrap();
    infinity_storage::dao::characters::selection::set_ship(&db, f.character, f.ship).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1", &[&f.character, &station]).await.unwrap();
    let (mut client, peer) = crate::services::tests::client_with_sde(db.clone(), f.character, sde).await;
    client.login.user_id = f.account;
    client.login.role = GM_ROLES;
    client.session.apply(vec![("userid", Value::Int(f.account)), ("corpid", Value::Int(1)),
        ("shipid", Value::Int(f.ship)), ("stationid", Value::Int(station)), ("solarsystemid2", Value::Int(system))]);
    let notices = register_online(&client.world, OnlineSession::from_session(&client.session).unwrap());
    (db, f, client, peer, notices, system, station)
}
async fn ship_call(c: &mut Client, method: &str) -> CallResult {
    let kwargs = Value::None;
    let station = c.session.int("stationid");
    let location = station.or_else(|| c.session.int("solarsystemid")).unwrap();
    let group = if station.is_some() { infinity_core::consts::GROUP_STATION } else { i64::from(infinity_core::consts::GROUP_SOLAR_SYSTEM) };
    let bind = Value::tuple([Value::Int(location), Value::Int(group)]);
    let call = Call { request: None, service: "ship", method, args: &[], kwargs: &kwargs, bound: true, bind_params: Some(&bind) };
    crate::services::dispatch(c, &call).await
}
async fn officers(world: &Arc<World>, system: i64, character: i64) -> Vec<i64> {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let ready = world.with(system, move |s| s.police.entries.get(&character)
                .filter(|entry| !entry.spawning && !entry.npcs.is_empty() && entry.npcs.iter().all(|id| s.npc_has_target(*id)))
                .map(|entry| entry.npcs.clone())).await.flatten();
            if let Some(ids) = ready { return ids; }
            assert!(world.after(system, 100).await);
        }
    }).await.expect("real police brains acquire the player")
}
async fn assert_gone(world: &Arc<World>, system: i64, character: i64, ids: Vec<i64>) {
    assert!(world.with(system, move |s| !s.police.entries.contains_key(&character)
        && ids.iter().all(|id| !s.contains(*id) && !s.is_npc(*id))).await.unwrap());
}
async fn assert_warning_and_lock(notices: &mut Notices) {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let (mut warning, mut locked) = (false, false);
        while !(warning && locked) {
            let (event, args) = notices.recv().await.expect("live pilot notification channel");
            if event == "OnRemoteMessage" && args.first() == Some(&Value::str(messages::MSG_CUSTOM_NOTIFY)) {
                warning |= args.get(1) == Some(&Value::dict([("notify", Value::unicode(messages::police::INBOUND))]));
            }
            locked |= event == "OnTarget" && args.first() == Some(&Value::str("otheradd"));
        }
    }).await.expect("warning and ordinary NPC lock-completion notifications");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn low_security_undock_targets_with_real_npcs_and_dock_logout_clean_up() {
    let (db, f, mut c, _peer, mut notices, system, station) = setup().await;
    let world = c.world.clone();
    let result = crate::tests::catch_scenario(async {
        rpc(&mut c, "/secstatus -5").await.unwrap();
        ship_call(&mut c, "Undock").await.unwrap();
        let ids = officers(&world, system, f.character).await;
        assert_warning_and_lock(&mut notices).await;
        assert!(!super::super::concord_pursuit(f.character));
        assert!(super::super::control::snapshot(&db, f.character).await.unwrap().criminal.is_none());
        let original = ids.clone();
        assert!(world.with(system, move |s| original.iter().all(|id| s.ball(*id)
            .and_then(|ball| s.sde().and_then(|sde| sde.types.get(ball.type_id)))
            .is_some_and(|kind| kind.group_id == Some(rules::GROUP_POLICE)))).await.unwrap());
        let identity = Identity::from_session(&c.session);
        ship::transition_fixture::dock_at_station(&mut c, &identity, system, station, f.ship).await;
        assert_gone(&world, system, f.character, ids).await;
        // Logging out during a fresh warning retires its original incarnation;
        // the queued timer must not create officers after that departure.
        ship_call(&mut c, "Undock").await.unwrap();
        let identity = Identity::from_session(&c.session);
        crate::services::presence::leave(&identity, Some(f.account), &db, &world, &c.chat, &c.sde,
            Some(system), Some(c.session.sid), || {}).await.unwrap();
        assert!(world.after(system, seconds_to_ms(infinity_config::game().crimewatch.police_delay_secs as f64)).await);
        assert_gone(&world, system, f.character, vec![]).await;
        assert!(infinity_storage::dao::items::inventory::type_id(&db, f.ship).await.unwrap().is_some());
    }).await;
    fixture::cleanup_ship(&db, Some(&world), f).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn standing_decline_in_space_triggers_police_and_ejection_exempts_the_capsule() {
    let (db, f, mut c, _peer, mut notices, system, _) = setup().await;
    let world = c.world.clone();
    let result = crate::tests::catch_scenario(async {
        ship_call(&mut c, "Undock").await.unwrap();
        assert!(world.after(system, 1_000).await);
        assert!(world.with(system, move |s| s.police.entries.get(&f.character).is_none_or(|entry| entry.ticket.is_none())).await.unwrap());
        let faction = rules::empire(&c.sde, system).unwrap().0;
        rpc(&mut c, &format!("/setstanding {faction} {} -10", f.character)).await.unwrap();
        let ids = officers(&world, system, f.character).await;
        assert_warning_and_lock(&mut notices).await;
        assert!(!super::super::concord_pursuit(f.character));
        assert!(super::super::control::snapshot(&db, f.character).await.unwrap().criminal.is_none());
        // Let the normal ship-change cooldown elapse; no test-only timer bypass.
        assert!(world.after(system, 15_000).await);
        ship_call(&mut c, "Eject").await.unwrap();
        assert_gone(&world, system, f.character, ids).await;
        let capsule = c.session.int("shipid").unwrap();
        assert_ne!(capsule, f.ship);
        assert!(world.after(system, seconds_to_ms(infinity_config::game().crimewatch.police_delay_secs as f64)).await);
        assert!(world.with(system, move |s| s.pilot_ball(f.character)
            .and_then(|ball| s.sde().and_then(|sde| sde.types.get(ball.type_id)))
            .is_some_and(|kind| kind.group_id == Some(GROUP_CAPSULE))
            && s.police.entries.get(&f.character).is_none_or(|entry| entry.ticket.is_none() && entry.npcs.is_empty())).await.unwrap());
        let identity = Identity::from_session(&c.session);
        crate::services::presence::leave(&identity, Some(f.account), &db, &world, &c.chat, &c.sde,
            Some(system), Some(c.session.sid), || {}).await.unwrap();
        assert!(!world.is_online(f.character));
        assert_gone(&world, system, f.character, vec![]).await;
    }).await;
    db.execute("DELETE FROM game.standings WHERE char_id=$1", &[&f.character]).await.unwrap();
    fixture::cleanup_ship(&db, Some(&world), f).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn security_decline_in_space_and_system_transfer_fence_the_original_ship_generation() {
    let (db, f, mut c, _peer, mut notices, system, _) = setup().await;
    let world = c.world.clone();
    let result = crate::tests::catch_scenario(async {
        ship_call(&mut c, "Undock").await.unwrap();
        rpc(&mut c, "/secstatus -5").await.unwrap();
        let ids = officers(&world, system, f.character).await;
        let old_ids = ids;
        assert_warning_and_lock(&mut notices).await;
        let old_generation = world.with(system, move |s| s.combat_membership_generation(f.ship)).await.flatten().unwrap();
        let destination = c.sde.map.systems().find(|row| row.solar_system_id != system
            && rules::empire(&c.sde, row.solar_system_id).is_some()).unwrap().solar_system_id;
        ship::transition_fixture::transfer(&mut c, destination, [1.0e12, 0.0, 0.0]).await.unwrap();
        assert_gone(&world, system, f.character, old_ids.clone()).await;
        assert!(world.with(system, move |s| s.ball(f.ship).is_none()
            && s.combat_membership_generation(f.ship).is_none()).await.unwrap());
        let new_generation = world.with(destination, move |s| s.pilot_ball(f.character)
            .filter(|ball| ball.id == f.ship).and_then(|_| s.combat_membership_generation(f.ship))).await.flatten().unwrap();
        assert_ne!((system, old_generation), (destination, new_generation));
        // Both transfer and new local admission run through the production
        // checkpoint/publication path; the original officers cannot follow.
        let ids = officers(&world, destination, f.character).await;
        assert!(ids.iter().all(|id| !old_ids.contains(id)));
        assert!(!super::super::concord_pursuit(f.character));
        let identity = Identity::from_session(&c.session);
        crate::services::presence::leave(&identity, Some(f.account), &db, &world, &c.chat, &c.sde,
            Some(destination), Some(c.session.sid), || {}).await.unwrap();
        assert_gone(&world, destination, f.character, ids).await;
    }).await;
    fixture::cleanup_ship(&db, Some(&world), f).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
