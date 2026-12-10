//! Director headquarters relocation at an ordinary station, assets and primary refusals.
use crate::services::tests::{self, fixture};
use super::aggression::{rpc, row_field};
use marshal::Value;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn ordinary_station_move_refreshes_headquarters_without_moving_assets() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let director = fixture::create(&db).await.unwrap();
    let member = fixture::create(&db).await.unwrap();
    let (mut c, _peer) = tests::client(db.clone(), director.character).await;
    let stations: Vec<_> = c.sde.map.stations().filter(|station| station.solar_system_id.is_some()
        && c.sde.map.celestial(station.station_id).is_some_and(|celestial| celestial.x.is_some() && celestial.y.is_some() && celestial.z.is_some()))
        .take(2).map(|station| station.station_id).collect();
    let (old, station) = (stations[0], stations[1]);
    let system = c.sde.map.station(station).unwrap().solar_system_id.unwrap();
    let corp = fixture::create_corporation(&db, director.character, old).await.unwrap();
    fixture::assign_corporation(&db, director.character, corp, infinity_core::consts::ROLE_DIRECTOR).await.unwrap();
    fixture::assign_corporation(&db, member.character, corp, 0).await.unwrap();
    infinity_storage::dao::corporations::shares::initialize(&db, corp, 1000).await.unwrap();
    db.execute("UPDATE game.corporations SET member_limit=100 WHERE corporation_id=$1", &[&corp]).await.unwrap();
    let hull = infinity_storage::dao::items::creation::rookie_ship(&db, infinity_core::consts::TYPE_CAPSULE,
        director.character, station, infinity_core::consts::FLAG_HANGAR).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=$2,solar_system_id=$3,ship_id=$4 WHERE character_id=$1",
        &[&director.character, &station, &system, &hull]).await.unwrap();
    let kind = c.sde.types.iter().next().unwrap().type_id;
    let asset = infinity_storage::dao::items::transfers::insert(&db, kind, corp, old, infinity_core::consts::FLAG_CORP_DELIVERIES, 1).await.unwrap();
    c.session.apply(vec![("corpid", Value::Int(corp)), ("stationid", Value::Int(station)), ("hqID", Value::Int(old)),
        ("shipid", Value::Int(hull)), ("solarsystemid2", Value::Int(system))]);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    c.world.register_pilot(member.character, tx);
    let result = crate::tests::catch_scenario(async {
        fixture::organization_content(&db, &c.sde, &c.world).await;
        assert!(rpc(&mut c, "corpStationMgr", "MoveCorpHQHere", Some(old), &[]).await.is_err(), "forged binding cannot choose another station");
        assert_eq!(rpc(&mut c, "corpStationMgr", "MoveCorpHQHere", Some(station), &[]).await.unwrap(), Value::None);
        let public = rpc(&mut c, "corpmgr", "GetPublicInfo", None, &[Value::Int(corp)]).await.unwrap();
        assert_eq!(row_field(&public, "stationID"), &Value::Int(station));
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(events.iter().any(|(event,args)| event=="OnCorporationChanged" && args.first()==Some(&Value::Int(corp))));
        assert!(events.iter().any(|(event,args)| event=="__session" && args==&vec![Value::tuple([Value::str("hqID"),Value::Int(station)])]));
        let stored = db.query_one("SELECT location_id,owner_id,quantity FROM game.items WHERE item_id=$1", &[&asset]).await.unwrap();
        assert_eq!((stored.get::<_,i64>("location_id"),stored.get::<_,i64>("owner_id"),stored.get::<_,i64>("quantity")),(old,corp,1));
        assert_eq!(db.query_one("SELECT count(*) AS count FROM game.offices WHERE corporation_id=$1", &[&corp]).await.unwrap().get::<_,i64>("count"),0);
        assert_eq!(rpc(&mut c, "corpStationMgr", "MoveCorpHQHere", Some(station), &[]).await.unwrap(),Value::None);
        assert!(rx.try_recv().is_err(), "same headquarters is a no-op");
        c.session.apply(vec![("charid",Value::Int(member.character))]);
        assert!(rpc(&mut c,"corpStationMgr","MoveCorpHQHere",Some(station),&[]).await.is_err());
        c.session.apply(vec![("charid",Value::Int(director.character))]);
        let identity = infinity_service::identity::Identity::from_session(&c.session);
        let undocked = crate::services::ship::ship::undock(&identity, &db, &c.world, &c.sde, None, None).await.unwrap();
        drop(undocked.ship_guard);
        drop(undocked.economy);
        assert!(undocked.change.updates.contains(&("stationid", Value::None)));
        assert_eq!(c.session.int("stationid"), Some(station));
        assert!(rpc(&mut c,"corpStationMgr","MoveCorpHQHere",Some(station),&[]).await.is_err(),"stale docked session cannot relocate");
        c.change_session(undocked.change.updates);
        assert!(rpc(&mut c,"corpStationMgr","MoveCorpHQHere",Some(station),&[]).await.is_err(),"in-space session cannot relocate");
        c.world.remove_ball(system, hull).await;
        c.world.flush_positions().await.unwrap();
    }).await;
    fixture::cleanup_corporation(&db, corp, &[director.character,member.character], 0).await.unwrap();
    fixture::cleanup(&db, director).await.unwrap(); fixture::cleanup(&db, member).await.unwrap();
    if let Err(panic)=result {std::panic::resume_unwind(panic);}
}
