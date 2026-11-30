//! Real slash/RPC shortcut flows; shared accounts, sessions and cleanup live in
//! the parent transport tests. No alternate movement or actor fixture is used.
use super::*;
use infinity_core::consts::{CATEGORY_CHARGE, TYPE_CAPSULE};

fn slash_refusal(error: CallError, reason: &str) {
    let CallError::User { msg, dict } = error else { panic!("expected slash refusal") };
    assert_eq!(msg, messages::MSG_SLASH_ERROR);
    assert_eq!(dict, vec![("reason".into(), Value::unicode(reason))]);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn shortcuts_depart_directly_and_return_home_with_hull_inventory_and_condition() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let ((station, source), home, remote_station) = stations(&sde);
    let remote = sde.map.station(remote_station).unwrap().solar_system_id.unwrap();
    let name = sde.map.system(remote).unwrap().name.as_ref().unwrap().clone();
    let f = crate::services::tests::fixture::create(&db).await.unwrap();
    let hull = infinity_storage::dao::items::creation::rookie_ship(&db, TYPE_CAPSULE, f.character, station, FLAG_HANGAR).await.unwrap();
    let charge_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_CHARGE)).unwrap().type_id;
    let cargo = infinity_storage::dao::items::transfers::insert(&db, charge_type, f.character, hull, FLAG_CARGO, 7).await.unwrap();
    infinity_storage::dao::characters::selection::set_ship(&db, f.character, hull).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=$2,solar_system_id=$3,home_station_id=NULL WHERE character_id=$1", &[&f.character,&station,&source]).await.unwrap();
    infinity_storage::dao::items::dogma::set_override(&db, hull, infinity_core::consts::dogma::ATTR_HULL_DAMAGE, 0.25).await.unwrap();
    let d = db.clone();
    let result = tokio::spawn(async move {
        let (mut c, _peer) = crate::services::tests::client_with_sde(d.clone(), f.character, sde.clone()).await;
        session(&mut c, f.account, f.character, hull, Some(station), source).await;
        // All new entries use the same GM boundary, including empty/quoted args.
        c.login.role = 0;
        for command in ["/dock".to_owned(), format!("/solar {remote}"), format!("/tele {}", f.character)] {
            slash_refusal(rpc(&mut c, &command).await.unwrap_err(), messages::gm::GM_ROLE_REQUIRED);
        }
        c.login.role = GM_ROLES;
        for command in ["/dock extra", "/solar", "/tele", "/solar ---"] {
            assert!(rpc(&mut c, command).await.is_err());
        }
        slash_refusal(rpc(&mut c, "/dock").await.unwrap_err(), messages::gm::GM_TRANSPORT_NO_HOME);
        d.execute("UPDATE game.characters SET home_station_id=$2 WHERE character_id=$1", &[&f.character, &home]).await.unwrap();
        assert_eq!(char_at(&d, f.character).await.0, Some(station));
        rpc(&mut c, &format!("/solar \"{}\"", name.to_uppercase())).await.unwrap();
        assert_eq!((c.session.int("stationid"), c.session.int("solarsystemid"), c.session.int("shipid")), (None, Some(remote), Some(hull)));
        assert_eq!(hull_at(&d, hull).await.0, remote);
        assert_eq!(hull_at(&d, hull).await.1, 0);
        assert!(c.world.with(source, move |s| s.ball(hull).is_some()).await.is_none_or(|present| !present), "no intermediate source-station hull");
        let health = c.world.with(remote, move |s| s.combat_health_scalars(hull).unwrap().1).await.unwrap();
        assert!((health[2] - 0.25).abs() < 1e-8);
        let online = c.world.online_session(f.character).unwrap();
        assert_eq!((online.station_id, online.system_id, online.ship_id), (None, Some(remote), Some(hull)));
        let channels = crate::services::chat::authority::system_channels(&sde, &online);
        assert!(channels.iter().any(|channel| channel.ends_with(&format!("_{remote}"))));
        super::super::super::send_state(&mut c).await.unwrap();
        let old_sender = c.destiny_tx.clone();
        rpc(&mut c, "/dock").await.unwrap();
        assert!(old_sender.is_closed(), "old observer channel cannot leak into station");
        assert!(c.world.with(remote, move |s| s.pilot_ball(f.character).is_none()).await.unwrap());
        assert_eq!((c.session.int("stationid"), c.session.int("solarsystemid"), c.session.int("solarsystemid2")), (Some(home), None, Some(source)));
        assert_eq!(hull_at(&d, hull).await, (home, FLAG_HANGAR, None, None));
        let before = c.outbox.len();
        rpc(&mut c, "/dock").await.unwrap();
        assert_eq!(c.outbox.len(), before, "validated home no-op sends no relocation");
        let row = d.query_one("SELECT location_id,quantity FROM game.items WHERE item_id=$1", &[&cargo]).await.unwrap();
        assert_eq!((row.get::<_, i64>("location_id"), row.get::<_, i64>("quantity")), (hull, 7));
        assert_eq!(infinity_storage::dao::characters::social::home_station_id(&d, f.character).await.unwrap(), Some(home));
        assert!(infinity_storage::dao::map_telemetry::visits(&d, f.character).await.unwrap().is_empty());
        assert!(d.query("SELECT event_id FROM game.progress_events WHERE subject_character_id=$1 AND kind IN ('Undocked','Jumped')", &[&f.character]).await.unwrap().is_empty());
        // Existing positive ID /tr forms share direct departure and docking.
        rpc(&mut c, &format!("/tr me {remote} noblock")).await.unwrap();
        rpc(&mut c, &format!("/tr {home}")).await.unwrap();
        assert_eq!(c.session.int("stationid"), Some(home));
    }).await;
    client_cleanup(&db, f.character, &[hull, cargo]).await;
    crate::services::tests::fixture::cleanup(&db, f).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn tele_follows_online_station_and_actor_without_pulling_target_and_refuses_offline() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let ((station, system), _, other_station) = stations(&sde);
    let other_system = sde.map.station(other_station).unwrap().solar_system_id.unwrap();
    let me = crate::services::tests::fixture::create(&db).await.unwrap();
    let target = crate::services::tests::fixture::create(&db).await.unwrap();
    let own_hull = infinity_storage::dao::items::creation::rookie_ship(&db, TYPE_CAPSULE, me.character, station, FLAG_HANGAR).await.unwrap();
    let target_hull = infinity_storage::dao::items::creation::rookie_ship(&db, TYPE_CAPSULE, target.character, other_station, FLAG_HANGAR).await.unwrap();
    for (f, hull, station, system) in [(&me, own_hull, station, system), (&target, target_hull, other_station, other_system)] {
        infinity_storage::dao::characters::selection::set_ship(&db, f.character, hull).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=$2,solar_system_id=$3 WHERE character_id=$1", &[&f.character,&station,&system]).await.unwrap();
    }
    let d = db.clone();
    let result = tokio::spawn(async move {
        let (mut c, _peer) = crate::services::tests::client_with_sde(d.clone(), me.character, sde.clone()).await;
        session(&mut c, me.account, me.character, own_hull, Some(station), system).await;
        let login = crate::handshake::Login { user_id: target.account, user_name: target.account.to_string(), role: GM_ROLES,
            client_id: target.character, session_id: target.character, language_id: "EN".into() };
        let (_listener, _peer_target, mut other) = crate::services::tests::connected_client(d.clone(), sde.clone(), c.world.clone(), c.cfg.clone(), login).await;
        session(&mut other, target.account, target.character, target_hull, Some(other_station), other_system).await;
        let target_before = other.world.online_session(target.character).unwrap();
        let name: String = d.query_one("SELECT name FROM game.characters WHERE character_id=$1", &[&target.character]).await.unwrap().get("name");
        rpc(&mut c, &format!("/tele \"{name}\"")).await.unwrap();
        assert_eq!(c.session.int("stationid"), Some(other_station));
        assert_eq!(other.world.online_session(target.character).unwrap(), target_before);
        assert_eq!(hull_at(&d, target_hull).await.0, other_station);
        rpc(&mut other, &format!("/solar {other_system}")).await.unwrap();
        let live_target = other.world.online_session(target.character).unwrap();
        // A real actor command moves the target without changing its saved
        // position, proving that `/tele` does not use a stale DB fallback.
        assert!(super::super::super::transition_fixture::place_stopped(&other.world, other_system,
            target_hull, [123_456_789.0, 987_654_321.0, 0.0]).await);
        let target_position = other.world.with(other_system, move |s| s.sample_position(target_hull).unwrap()).await.unwrap();
        rpc(&mut c, &format!("/tele {}", target.character)).await.unwrap();
        assert_eq!(c.session.int("solarsystemid"), Some(other_system));
        let own_position = c.world.with(other_system, move |s| s.sample_position(own_hull).unwrap()).await.unwrap();
        assert_eq!((own_position[1], own_position[2]), (target_position[1], target_position[2]));
        assert!(own_position[0] > target_position[0]);
        assert_eq!(other.world.online_session(target.character).unwrap(), live_target);
        assert_eq!(other.session.int("shipid"), Some(target_hull));
        assert!(other.world.unregister_pilot_generation(target.character, Some(live_target.session_id)));
        let before = char_at(&d, me.character).await;
        slash_refusal(rpc(&mut c, &format!("/tele {}", target.character)).await.unwrap_err(), messages::gm::GM_TRANSPORT_TARGET_OFFLINE);
        assert_eq!(char_at(&d, me.character).await, before);
        c.world.remove_ball(other_system, own_hull).await;
        c.world.remove_ball(other_system, target_hull).await;
    }).await;
    client_cleanup(&db, me.character, &[own_hull]).await;
    client_cleanup(&db, target.character, &[target_hull]).await;
    crate::services::tests::fixture::cleanup(&db, me).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, target).await.unwrap();
    result.unwrap();
}
