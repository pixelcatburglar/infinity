//! Locked physical lifetime increment and transaction rollback.
use infinity_storage::dao::items::ship_kill_counts::*;
use {infinity_storage::dao::items::creation, infinity_storage::dao::items::parent_locks, infinity_storage::dao::items::parent_locks::LockRequest, infinity_storage::dao::items::parent_locks::LockStrength, infinity_storage::dao::items::ship_assembly};

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn increment_checks_lifetime_and_rolls_back_at_limit() {
    crate::tests::init_config();
    crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut client = crate::dao::tests::native_client().await;
    let tx = client.transaction().await.unwrap();
    let hull: i32 = tx.query_one("SELECT type_id FROM sde.inv_types WHERE category_id=$1 LIMIT 1", &[&infinity_core::consts::CATEGORY_SHIP]).await.unwrap().get("type_id");
    let ship = creation::positioned(&tx, hull, 1, 1, [0.0; 3]).await.unwrap();
    ship_assembly::begin_new(&tx, &[ship]).await.unwrap();
    let id = ship_assembly::parse_id(tx.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&ship]).await.unwrap().get("ship_assembly_id")).unwrap().unwrap();
    let locks = parent_locks::lock(&tx, &[ship], &[LockRequest { item_id: ship, strength: LockStrength::Update }]).await.unwrap();
    assert_eq!(increment_for_assembly(&tx, ship, hull + 1, id, &locks).await.unwrap(), Increment::Ineligible);
    let wrong = std::num::NonZeroI64::new(if id.get() == 1 { 2 } else { 1 }).unwrap();
    assert_eq!(increment_for_assembly(&tx, ship, hull, wrong, &locks).await.unwrap(), Increment::Ineligible);
    assert!(tx.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&ship]).await.unwrap().is_none());
    tx.batch_execute("SAVEPOINT award").await.unwrap();
    assert_eq!(increment_for_assembly(&tx, ship, hull, id, &locks).await.unwrap(), Increment::Applied { before: 0, after: 1 });
    assert_eq!(increment_for_assembly(&tx, ship, hull, id, &locks).await.unwrap(), Increment::Applied { before: 1, after: 2 });
    tx.batch_execute("ROLLBACK TO SAVEPOINT award").await.unwrap();
    assert!(tx.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&ship]).await.unwrap().is_none());
    set_player_kills(&tx, ship, i64::MAX).await.unwrap();
    assert_eq!(increment_for_assembly(&tx, ship, hull, id, &locks).await.unwrap(), Increment::AtLimit);
    assert_eq!(tx.query_one("SELECT player_kills FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&ship]).await.unwrap().get::<_, i64>("player_kills"), i64::MAX);
    tx.execute("UPDATE game.items SET singleton=false WHERE item_id=$1", &[&ship]).await.unwrap();
    assert_eq!(increment_for_assembly(&tx, ship, hull, id, &locks).await.unwrap(), Increment::Ineligible);
    tx.rollback().await.unwrap();
}
