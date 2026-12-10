//! A live fuel consumer crosses a real manual stack boundary and cold entry.
use super::*;
use std::{sync::Arc, time::Duration};
use infinity_core::consts::{CATEGORY_MODULE, CATEGORY_SHIP, FLAG_FITTING_FIRST};
use infinity_storage::dao::items::dogma;
use crate::{db::Db, services};
use infinity_service::call::Call;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn cycle_debit_ignores_hull_sql_lock_and_manual_split_settles_once() {
    crate::tests::init_config();
    let cfg = crate::tests::database::test_database();
    let db = Db::connect(&cfg).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let fixture = services::tests::fixture::create(&db).await.unwrap();
    let owner = fixture.character;
    let (mut client, _peer) = services::tests::client_with_sde(db.clone(), owner, sde.clone()).await;
    let location = services::tests::fixture::default_location(&sde);
    let system = location.system;
    let result = crate::tests::catch_scenario(async {
        let ship_type = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP)).unwrap().type_id;
        let module_type = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_MODULE)).unwrap().type_id;
        let fuel = sde.types.iter().find(|ty| ty.group_id == Some(GROUP_ICE_PRODUCT)).unwrap().type_id;
        let insert = "INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,$5,$6,true) RETURNING item_id";
        let ship: i64 = db.query_one(insert, &[&ship_type, &owner, &system, &0_i32, &1_i64, &true]).await.unwrap().get("item_id");
        let module: i64 = db.query_one(insert, &[&module_type, &owner, &ship, &FLAG_FITTING_FIRST, &1_i64, &true]).await.unwrap().get("item_id");
        let stack: i64 = db.query_one(insert, &[&fuel, &owner, &ship, &FLAG_CARGO, &8_i64, &false]).await.unwrap().get("item_id");
        db.execute("UPDATE game.characters SET ship_id=$2 WHERE character_id=$1", &[&owner, &ship]).await.unwrap();
        dogma::set_override(&db, module, ATTR_CONSUMPTION_TYPE, f64::from(fuel)).await.unwrap();
        dogma::set_override(&db, module, ATTR_CONSUMPTION_QUANTITY, 2.0).await.unwrap();
        client.session.apply(vec![("shipid", Value::Int(ship)), ("solarsystemid", Value::Int(system)), ("constellationid", Value::Int(location.constellation)), ("regionid", Value::Int(location.region)), ("stationid", Value::None)]);
        let cx = Ctx { db: db.clone(), world: client.world.clone(), notify: client.notify_tx.clone(), char_id: owner, ship_id: ship, system_id: system };
        let fit = Fit::load(&db, sde.clone(), owner, ship).await.unwrap();
        let requirements = super::super::requirements(&fit.dogma, &[Module { id: module, type_id: module_type, flag: FLAG_FITTING_FIRST }], Vec::new()).unwrap();
        let membership = super::fixture::install(&cx, fit, ship_type).await;
        let gate = cx.world.lock_condition_snapshot(system).await.unwrap();
        let (mut blocker, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
        let driver = tokio::spawn(async move { connection.await.unwrap(); });
        let tx = blocker.transaction().await.unwrap();
        tx.query_one("SELECT item_id FROM game.items WHERE item_id=$1 FOR UPDATE", &[&ship]).await.unwrap();
        let requirements = tokio::time::timeout(Duration::from_secs(5), consume_cycle(&cx, requirements, Some(membership)))
            .await.expect("a recurring fuel debit must not wait for SQL").unwrap();
        assert_eq!(load_items(&db, &sde, ItemQuery::Id(stack)).await.unwrap()[0].quantity, 8);
        tx.rollback().await.unwrap();
        drop(blocker);
        driver.await.unwrap();
        drop(gate);
        let args = [Value::Int(ship), Value::Int(stack), Value::Int(1), Value::Int(owner)];
        let call = Call { request: None, service: "invbroker", method: "SplitStack", args: &args, kwargs: &Value::None, bound: true, bind_params: None };
        let split = services::dispatch(&mut client, &call).await.unwrap().as_int().unwrap();
        let rows = load_items(&db, &sde, ItemQuery::LocationOwnerFlags(ship, owner, &[FLAG_CARGO])).await.unwrap();
        assert_eq!(rows.iter().map(|row| row.quantity).sum::<i64>(), 6);
        assert_eq!(rows.iter().find(|row| row.item_id == split).unwrap().quantity, 1);
        let requirements = consume_cycle(&cx, requirements, Some(membership)).await.unwrap();
        let effective = crate::space::combat::cargo::effective(&cx.world, Some(system), rows).await.unwrap();
        assert_eq!(effective.iter().map(|row| row.quantity).sum::<i64>(), 4);
        cx.world.flush_positions().await.unwrap();
        cx.world.quiesce_loaded().await;
        let cold_world = crate::space::World::new(db.clone(), sde.clone(), 1);
        let cold = Ctx { world: cold_world, ..cx.clone() };
        let fit = Fit::load(&db, sde.clone(), owner, ship).await.unwrap();
        let membership = super::fixture::install(&cold, fit, ship_type).await;
        let _ = consume_cycle(&cold, requirements, Some(membership)).await.unwrap();
        let remaining = crate::space::combat::cargo::effective(&cold.world, Some(system),
            load_items(&db, &sde, ItemQuery::LocationOwnerFlags(ship, owner, &[FLAG_CARGO])).await.unwrap()).await.unwrap();
        assert_eq!(remaining.iter().map(|row| row.quantity).sum::<i64>(), 2);
        cold.world.flush_positions().await.unwrap();
        cold.world.quiesce_loaded().await;
    }).await;
    let cleanup = crate::tests::catch_scenario(async {
        db.execute("DELETE FROM game.item_attributes WHERE item_id IN (SELECT item_id FROM game.items WHERE owner_id=$1)", &[&owner]).await.unwrap();
        services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    }).await;
    if let Err(cleanup) = cleanup {
        if let Err(original) = result { std::panic::resume_unwind(original); }
        std::panic::resume_unwind(cleanup);
    }
    if let Err(original) = result { std::panic::resume_unwind(original); }
}
