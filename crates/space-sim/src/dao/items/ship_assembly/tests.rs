//! Permanent database regressions for assembly lifetime serials: creation
//! initialization, invariant refusals and the startup cutover's replay
//! validation. They run against the dedicated SDE database and never open a
//! client connection or mutate World.
use infinity_storage::dao::items::ship_assembly::*;
use crate::db::Db;

async fn owned_rows(db: &Db, owner: i64) -> Vec<(i64, Option<i64>)> {
    db.query("SELECT item_id, ship_assembly_id FROM game.items WHERE owner_id = $1 ORDER BY item_id", &[&owner])
        .await.unwrap().iter()
        .map(|row| (row.get("item_id"), row.get("ship_assembly_id"))).collect()
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL; run serially"]
async fn begin_new_assigns_distinct_lives_once() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner: i64 = db.query_one("SELECT nextval('game.items_item_id_seq') AS id", &[]).await.unwrap().get("id");
    let hull: i32 = db.query_one("SELECT type_id FROM sde.inv_types WHERE category_id=$1 LIMIT 1", &[&infinity_core::consts::CATEGORY_SHIP]).await.unwrap().get("type_id");
    let first = infinity_storage::dao::items::creation::positioned(&db, hull, owner, 1, [0.0; 3]).await.unwrap();
    let second = infinity_storage::dao::items::creation::positioned(&db, hull, owner, 1, [0.0; 3]).await.unwrap();
    begin_new(&db, &[first, second]).await.unwrap();
    let rows = owned_rows(&db, owner).await;
    let serials: Vec<i64> = rows.iter().filter_map(|(_, serial)| *serial).collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(serials.len(), 2);
    assert_ne!(serials[0], serials[1]);
    assert!(serials.iter().all(|serial| *serial > 0));
    // A second initialization is an invariant error, never a rotation.
    assert!(begin_new(&db, &[first]).await.is_err());
    assert_eq!(owned_rows(&db, owner).await, rows);
    assert!(begin_new(&db, &[]).await.is_ok());
    db.execute("DELETE FROM game.items WHERE owner_id = $1", &[&owner]).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL; run serially"]
async fn begin_new_refuses_packaged_stacked_and_duplicate_rows() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner: i64 = db.query_one("SELECT nextval('game.items_item_id_seq') AS id", &[]).await.unwrap().get("id");
    let hull: i32 = db.query_one("SELECT type_id FROM sde.inv_types WHERE category_id=$1 LIMIT 1", &[&infinity_core::consts::CATEGORY_SHIP]).await.unwrap().get("type_id");
    let packaged: i64 = db.query_one(
        "INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) \
         VALUES ($2, $1, 1, 0, 1, false) RETURNING item_id", &[&owner, &hull],
    ).await.unwrap().get("item_id");
    let stacked: i64 = db.query_one(
        "INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) \
         VALUES ($2, $1, 1, 0, 5, false) RETURNING item_id", &[&owner, &hull],
    ).await.unwrap().get("item_id");
    assert!(begin_new(&db, &[packaged]).await.is_err());
    assert!(begin_new(&db, &[stacked]).await.is_err());
    assert!(begin_new(&db, &[packaged, packaged]).await.is_err());
    let mut client = crate::dao::tests::native_client().await;
    let tx = client.transaction().await.unwrap();
    let valid = infinity_storage::dao::items::creation::positioned(&tx, hull, owner, 1, [0.0; 3]).await.unwrap();
    tx.batch_execute("SAVEPOINT mixed_batch").await.unwrap();
    assert!(begin_new(&tx, &[valid, packaged]).await.is_err());
    tx.batch_execute("ROLLBACK TO SAVEPOINT mixed_batch").await.unwrap();
    assert_eq!(tx.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&valid]).await.unwrap().get::<_, Option<i64>>("ship_assembly_id"), None);
    tx.rollback().await.unwrap();
    db.execute("DELETE FROM game.items WHERE owner_id = $1", &[&owner]).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn cut_over_schema_validates_and_replays_without_repopulation() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    // Startup applied the schema and the cutover marker; both entry points must
    // accept the completed state without a full inventory rewrite.
    migration::validate(&db).await.unwrap();
    migration::migrate(&db).await.unwrap();
}
