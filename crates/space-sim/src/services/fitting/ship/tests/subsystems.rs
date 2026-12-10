//! Real ship-service assembly, inventory conservation and departure refusal.
use infinity_core::consts::{*, dogma::subsystems::*};
use infinity_service::{call::{Call, CallResult}, items::load_items};
use infinity_storage::dao::items::{loading::ItemQuery, transfers};
use marshal::Value;

async fn rpc(c: &mut crate::client::Client, method: &str, args: &[Value], kwargs: &Value) -> CallResult {
    let call = Call { request: None, service: "ship", method, args, kwargs, bound: true, bind_params: None };
    crate::services::ship::dispatch(c, &call).await.unwrap()
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn modular_assembly_conserves_stacks_and_refuses_incomplete_departure() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let (mut client, _peer) = crate::services::tests::client_with_sde(db.clone(), fixture.character, sde.clone()).await;
        let station = sde.map.stations().next().unwrap();
        let (station, system) = (station.station_id, station.solar_system_id.unwrap());
        db.execute("UPDATE game.characters SET station_id=$2, solar_system_id=$3 WHERE character_id=$1",
            &[&fixture.character, &station, &system]).await.unwrap();
        client.session.apply(vec![("stationid", Value::Int(station)), ("solarsystemid", Value::None), ("solarsystemid2", Value::Int(system))]);
        let hull_type = sde.types.iter().find(|ty| ty.published == Some(true)
            && ty.group_id.map(i64::from) == Some(GROUP_STRATEGIC_CRUISER)).unwrap().type_id;
        let hull = transfers::insert(&db, hull_type, fixture.character, station, FLAG_HANGAR, 2).await.unwrap();
        let mut selected = Vec::new();
        for flag in FLAG_SUBSYSTEM_FIRST..=FLAG_SUBSYSTEM_SLOT3 {
            let ty = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_SUBSYSTEM)
                && ty.attribute(SUBSYSTEM_SLOT) == Some(f64::from(flag))
                && ty.attribute(FITS_TO_SHIP_TYPE) == Some(f64::from(hull_type))).unwrap().type_id;
            selected.push(transfers::insert(&db, ty, fixture.character, station, FLAG_HANGAR,
                if flag == FLAG_SUBSYSTEM_FIRST { 2 } else { 1 }).await.unwrap());
        }
        let before = client.outbox.len();
        let duplicate = Value::Dict(vec![(Value::str("subSystems"), Value::list([selected[0], selected[0], selected[2], selected[3]].map(Value::Int)))]);
        assert!(rpc(&mut client, "AssembleShip", &[Value::Int(hull)], &duplicate).await.is_err());
        assert_eq!(client.outbox.len(), before, "refused assembly must not notify");
        let packaged = load_items(&db, &sde, ItemQuery::Id(hull)).await.unwrap().pop().unwrap();
        assert!(!packaged.singleton); assert_eq!(packaged.quantity, 2);
        for &id in &selected {
            let item = load_items(&db, &sde, ItemQuery::Id(id)).await.unwrap().pop().unwrap();
            assert_eq!(item.location_id, station); assert!(!item.singleton);
        }
        let kwargs = Value::Dict(vec![(Value::str("subSystems"), Value::list(selected.iter().copied().map(Value::Int)))]);
        let ship = rpc(&mut client, "AssembleShip", &[Value::Int(hull)], &kwargs).await.unwrap().as_int().unwrap();
        assert_ne!(ship, hull, "one hull must split from the packaged stack");
        let packaged = load_items(&db, &sde, ItemQuery::Id(hull)).await.unwrap().pop().unwrap();
        assert!(!packaged.singleton); assert_eq!(packaged.quantity, 1);
        let fitted = load_items(&db, &sde, ItemQuery::Location(ship)).await.unwrap();
        assert_eq!(fitted.len(), VISIBLE_SUBSYSTEMS as usize);
        for flag in FLAG_SUBSYSTEM_FIRST..=FLAG_SUBSYSTEM_SLOT3 {
            let item = fitted.iter().find(|item| item.flag_id == flag).unwrap();
            assert_eq!(item.quantity, 1); assert!(item.singleton);
            assert_eq!(item.owner_id, fixture.character);
        }
        let remainder = load_items(&db, &sde, ItemQuery::Id(selected[0])).await.unwrap().pop().unwrap();
        assert_eq!(remainder.location_id, station); assert_eq!(remainder.quantity, 1); assert!(!remainder.singleton);
        assert_eq!(client.outbox.len() - before, 7, "hull source/new hull, subsystem source/new split and three moves");
        assert_eq!(rpc(&mut client, "CheckEnoughSubSystemToUndock", &[Value::Int(ship)], &Value::None).await.unwrap(), Value::Bool(true));

        // A legitimate GM-created empty cruiser must not bypass ordinary Undock.
        let incomplete = super::super::gm_create_ship(&mut client, fixture.character, hull_type).await.unwrap();
        assert_eq!(rpc(&mut client, "CheckEnoughSubSystemToUndock", &[Value::Int(incomplete)], &Value::None).await.unwrap(), Value::Bool(false));
        db.execute("UPDATE game.characters SET ship_id=$2 WHERE character_id=$1", &[&fixture.character, &incomplete]).await.unwrap();
        client.session.apply(vec![("shipid", Value::Int(incomplete))]);
        let before = client.outbox.len();
        let refusal = rpc(&mut client, "Undock", &[], &Value::None).await;
        assert!(matches!(refusal, Err(infinity_service::call::CallError::User { ref dict, .. })
            if dict.iter().any(|(key, value)| key == "notify" && *value == Value::unicode(infinity_core::messages::fitting::RACK))),
            "ordinary Undock must reach subsystem admission: {refusal:?}");
        assert_eq!(client.session.int("stationid"), Some(station));
        let item = load_items(&db, &sde, ItemQuery::Id(incomplete)).await.unwrap().pop().unwrap();
        assert_eq!(item.location_id, station); assert_eq!(item.flag_id, FLAG_HANGAR);
        assert_eq!(client.outbox.len(), before);
        let ordinary = super::super::gm_create_ship(&mut client, fixture.character, TYPE_CAPSULE).await.unwrap();
        assert_eq!(rpc(&mut client, "CheckEnoughSubSystemToUndock", &[Value::Int(ordinary)], &Value::None).await.unwrap(), Value::Bool(true));
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
