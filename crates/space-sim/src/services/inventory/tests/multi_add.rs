//! Multi-selection movement through the real bound inventory RPC.
use super::*;
use infinity_storage::dao::items::transfers;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn station_cargo_batch_is_atomic_and_rejects_foreign_selection() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = crate::services::tests::fixture::create(&db).await.unwrap();
    let other = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), f.character).await;
    let station = client.sde.map.stations().find(|row| row.solar_system_id.is_some()).unwrap().station_id;
    client.session.apply(vec![("stationid", Value::Int(station))]);
    let (hull_type, cargo, unit, capacity) = client.sde.types.iter().filter(|ty| ty.category_id == Some(CATEGORY_SHIP))
        .find_map(|hull| {
            let capacity = hull.attribute(ATTR_CAPACITY).or(hull.capacity).filter(|value| value.is_finite() && *value > 0.0)?;
            let cargo = client.sde.types.iter().find(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_CHARGE)
                && ty.volume.is_some_and(|unit| unit > 0.0 && unit * 8.0 < capacity && capacity / unit < 1_000_000.0))?;
            Some((hull.type_id, cargo.type_id, cargo.volume.unwrap(), capacity))
        }).unwrap();
    let ship = transfers::insert(&db, hull_type, f.character, station, FLAG_HANGAR, 1).await.unwrap();
    db.execute("UPDATE game.items SET singleton=true WHERE item_id=$1", &[&ship]).await.unwrap();
    let first = transfers::insert(&db, cargo, f.character, station, FLAG_HANGAR, 2).await.unwrap();
    let second = transfers::insert(&db, cargo, f.character, station, FLAG_HANGAR, 3).await.unwrap();
    let foreign = transfers::insert(&db, cargo, other.character, station, FLAG_HANGAR, 1).await.unwrap();
    let ship_bind = Value::tuple([Value::Int(ship)]);
    let hangar_bind = Value::tuple([Value::Int(station), Value::Int(CONTAINER_HANGAR), Value::Int(f.character)]);
    let cargo_flag = Value::dict([("flag", Value::Int(i64::from(FLAG_CARGO)))]);
    let hangar_flag = Value::dict([("flag", Value::Int(i64::from(FLAG_HANGAR)))]);
    let scenario = crate::tests::catch_scenario(async {
        for (bind, from, kwargs) in [(&ship_bind, station, &cargo_flag), (&hangar_bind, ship, &hangar_flag)] {
            let args = [Value::list([Value::Int(first), Value::Int(second)]), Value::Int(from)];
            let call = Call { request: None, service: INVENTORY, method: "MultiAdd", args: &args, kwargs, bound: true, bind_params: Some(bind) };
            assert_eq!(crate::services::dispatch(&mut client, &call).await.unwrap(), Value::None);
            let rows = load_items(&db, &client.sde, ItemQuery::Ids(&[first, second])).await.unwrap();
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|row| row.owner_id == f.character && row.location_id == if from == station { ship } else { station }));
            assert_eq!(rows.iter().map(|row| row.quantity).sum::<i64>(), 5);
        }
        let before = load_items(&db, &client.sde, ItemQuery::Ids(&[first, second, foreign])).await.unwrap().into_iter().map(|row| infinity_service::items::item_row(&row)).collect::<Vec<_>>();
        let args = [Value::list([Value::Int(first), Value::Int(foreign)]), Value::Int(station)];
        let call = Call { request: None, service: INVENTORY, method: "MultiAdd", args: &args, kwargs: &cargo_flag, bound: true, bind_params: Some(&ship_bind) };
        assert!(matches!(crate::services::dispatch(&mut client, &call).await, Err(CallError::User { .. })));
        assert_eq!(load_items(&db, &client.sde, ItemQuery::Ids(&[first, second, foreign])).await.unwrap().iter().map(infinity_service::items::item_row).collect::<Vec<_>>(), before);
        let too_large = (capacity / unit).floor() as i64 + 1;
        db.execute("UPDATE game.items SET quantity=$2 WHERE item_id=$1", &[&second, &too_large]).await.unwrap();
        let args = [Value::list([Value::Int(first), Value::Int(second)]), Value::Int(station)];
        let call = Call { request: None, service: INVENTORY, method: "MultiAdd", args: &args, kwargs: &cargo_flag, bound: true, bind_params: Some(&ship_bind) };
        assert!(matches!(crate::services::dispatch(&mut client, &call).await, Err(CallError::User { .. })));
        let rows = load_items(&db, &client.sde, ItemQuery::Ids(&[first, second])).await.unwrap();
        assert!(rows.iter().all(|row| row.location_id == station && row.flag_id == FLAG_HANGAR));
        assert_eq!(rows.iter().map(|row| row.quantity).sum::<i64>(), 2 + too_large);
    }).await;
    crate::services::tests::fixture::cleanup(&db, f).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, other).await.unwrap();
    scenario.unwrap();
}
