//! Startup assembly cutover and replay against the transactional schema fixture.
use super::*;
use {infinity_storage::dao::items::creation, infinity_storage::dao::items::fitting, infinity_storage::dao::items::loading::Item, infinity_storage::dao::items::parent_locks, infinity_storage::dao::items::parent_locks::LockRequest, infinity_storage::dao::items::parent_locks::LockStrength, infinity_storage::dao::items::repairable_ship as custody, infinity_storage::dao::items::ship_assembly::migration, infinity_storage::dao::repairable_ship, infinity_storage::dao::repairable_ship::ItemId, infinity_storage::dao::repairable_ship::LossSource, infinity_storage::dao::repairable_ship::NewGroup, infinity_storage::dao::repairable_ship::NewItem, infinity_storage::dao::repairable_ship::SourceKind, infinity_storage::dao::repairable_ship::Status};
use infinity_core::consts::CATEGORY_SHIP;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn assembly_schema_cutover_replay_and_rollback() {
    crate::tests::init_config();
    let db = Db::connect(&test_database()).await.unwrap();
    let before = rows(&db).await;
    let mut client = db.pool.get().await.unwrap();
    let tx = Transaction::from(client.transaction().await.unwrap());
    let cfg = DatabaseConfig { schema_on_start: true, schema_downgrade_guard: true, ..test_database() };
    tx.batch_execute("DROP SCHEMA game CASCADE").await.unwrap();
    apply(&tx, GAME_SCHEMA, &cfg, "assembly-fixture").await.unwrap();
    assert_eq!(rows(&tx.uncached()).await, 1);
    assert!(tx.query_one("SELECT EXISTS(SELECT 1 FROM game.ship_assembly_cutover_complete) AS present", &[]).await.unwrap().get::<_, bool>("present"));
    apply(&tx, GAME_SCHEMA, &cfg, "assembly-fixture").await.unwrap();
    assert_eq!(rows(&tx.uncached()).await, 1);
    let hull_row = tx.query_one("SELECT type_id,group_id FROM sde.inv_types WHERE category_id=$1 AND group_id IS NOT NULL LIMIT 1", &[&CATEGORY_SHIP]).await.unwrap();
    let hull: i32 = hull_row.get("type_id");
    let hull_group: i32 = hull_row.get("group_id");
    let other: i32 = tx.query_one("SELECT type_id FROM sde.inv_types WHERE category_id<>$1 AND category_id IS NOT NULL LIMIT 1", &[&CATEGORY_SHIP]).await.unwrap().get("type_id");
    let a: i64 = tx.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES($1,101,1,0,1,false) RETURNING item_id", &[&hull]).await.unwrap().get("item_id");
    let item = Item { item_id: a, type_id: hull, owner_id: 101, location_id: 1, flag_id: 0, quantity: 1, singleton: false, group_id: i64::from(hull_group), category_id: i64::from(CATEGORY_SHIP), custom_info: None, binding_owner: None };
    assert!(fitting::assemble_sources(&tx, &[(a, (item.clone(), Some(0)))].into_iter().collect(), 101, &None).await.unwrap());
    let stack: i64 = tx.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES($1,102,$2,0,2,false) RETURNING item_id", &[&hull, &a]).await.unwrap().get("item_id");
    let item = Item { item_id: stack, owner_id: 102, location_id: a, quantity: 2, ..item };
    assert!(fitting::assemble_sources(&tx, &[(stack, (item.clone(), Some(1)))].into_iter().collect(), 102, &None).await.unwrap());
    let b = fitting::insert_assembled(&tx, &item, 102, &None).await.unwrap();
    let dead = creation::positioned(&tx, hull, 101, 1, [4.0, 5.0, 6.0]).await.unwrap();
    let dead_child = creation::positioned(&tx, hull, 101, dead, [0.0; 3]).await.unwrap();
    let packaged: i64 = tx.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES($1,101,1,0,1,false) RETURNING item_id", &[&hull]).await.unwrap().get("item_id");
    let nonship = creation::positioned(&tx, other, 101, 1, [0.0; 3]).await.unwrap();
    tx.execute("INSERT INTO game.ship_kill_counts(ship_item_id,player_kills) VALUES($1,7)", &[&a]).await.unwrap();
    let id = ItemId::new(dead).unwrap();
    let shape = custody::capture_many(&tx, &[id]).await.unwrap().pop().unwrap();
    let group = repairable_ship::insert_group(&tx, &NewGroup { loss: LossSource { kind: SourceKind::PilotedShip, beneficiary: 101, shape: shape.clone(), system: 1, lethal_at: 1, sampled_position: [4.0, 5.0, 6.0] }, loss_id: None, destination_station: 1, payment_expires_at: 2 }).await.unwrap();
    let member = repairable_ship::insert_items(&tx, &[NewItem { group, item: id, original_owner: 101, type_id: hull, flag: shape.flag, quantity: 1, singleton: true, last_service_life: 1.0, repair_completed_at: 1 }]).await.unwrap()[0];
    let child_id = ItemId::new(dead_child).unwrap();
    let child_shape = custody::capture_many(&tx, &[child_id]).await.unwrap().pop().unwrap();
    repairable_ship::insert_items(&tx, &[NewItem { group, item: child_id, original_owner: 101, type_id: hull, flag: child_shape.flag, quantity: 1, singleton: true, last_service_life: 1.0, repair_completed_at: 1 }]).await.unwrap();
    let locks = parent_locks::lock(&tx, &[dead, dead_child], &[LockRequest { item_id: dead, strength: LockStrength::Update }, LockRequest { item_id: dead_child, strength: LockStrength::Update }]).await.unwrap();
    assert!(custody::move_to_custody(&tx, &locks, group, &[shape, child_shape]).await.unwrap());
    tx.execute("DELETE FROM game.ship_assembly_cutover_complete", &[]).await.unwrap();
    tx.batch_execute("SAVEPOINT forced_failure").await.unwrap();
    apply(&tx, GAME_SCHEMA, &cfg, "failed-build").await.unwrap();
    assert!(tx.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&a]).await.unwrap().get::<_, Option<i64>>("ship_assembly_id").is_some());
    assert!(tx.batch_execute("SELECT 1/0").await.is_err());
    tx.batch_execute("ROLLBACK TO SAVEPOINT forced_failure").await.unwrap();
    assert!(tx.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&a]).await.unwrap().get::<_, Option<i64>>("ship_assembly_id").is_none());
    assert!(!tx.query_one("SELECT EXISTS(SELECT 1 FROM game.ship_assembly_cutover_complete) AS present", &[]).await.unwrap().get::<_, bool>("present"));
    assert_eq!(tx.query_one("SELECT player_kills FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&a]).await.unwrap().get::<_, i64>("player_kills"), 7);
    assert_eq!(rows(&tx.uncached()).await, 1);
    apply(&tx, GAME_SCHEMA, &cfg, "assembly-fixture").await.unwrap();
    let serial = |row: &tokio_postgres::Row| row.get::<_, Option<i64>>("ship_assembly_id");
    let values = tx.query("SELECT item_id,ship_assembly_id FROM game.items WHERE item_id=ANY($1) ORDER BY item_id", &[&&[a,b,dead,dead_child,packaged,nonship][..]]).await.unwrap();
    let get = |id| serial(values.iter().find(|row| row.get::<_, i64>("item_id")==id).unwrap());
    let (life_a, life_b) = (get(a).unwrap(), get(b).unwrap());
    assert!(life_a > 0 && life_b > 0 && life_a != life_b);
    assert_eq!((get(dead), get(dead_child), get(packaged), get(nonship)), (None, None, None, None));
    let source = tx.query_one("SELECT source_ship_assembly_id,source_x FROM game.repairable_recovery_groups WHERE group_id=$1", &[&group.get()]).await.unwrap();
    assert_eq!((source.get::<_, Option<i64>>("source_ship_assembly_id"), source.get::<_, Option<f64>>("source_x")), (None, Some(4.0)));
    assert_eq!(tx.query_one("SELECT player_kills FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&a]).await.unwrap().get::<_, i64>("player_kills"), 7);
    assert_eq!(rows(&tx.uncached()).await, 1);
    apply(&tx, GAME_SCHEMA, &cfg, "assembly-fixture").await.unwrap();
    assert_eq!(tx.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&a]).await.unwrap().get::<_, Option<i64>>("ship_assembly_id"), Some(life_a));
    let off = DatabaseConfig { schema_on_start: false, ..cfg.clone() };
    apply(&tx, GAME_SCHEMA, &off, "ignored").await.unwrap();
    for (sql, item) in [
        ("UPDATE game.items SET ship_assembly_id=NULL WHERE item_id=$1", a),
        ("UPDATE game.items SET owner_id=101 WHERE item_id=$1", dead),
        ("UPDATE game.items SET ship_assembly_id=nextval('game.ship_assembly_id_seq') WHERE item_id=$1", dead),
        ("UPDATE game.items SET brain_slot=1 WHERE item_id=$1", a),
        ("UPDATE game.items SET quantity=2 WHERE item_id=$1", a),
        ("UPDATE game.items SET type_id=-1 WHERE item_id=$1", a),
        ("UPDATE game.items SET ship_assembly_id=nextval('game.ship_assembly_id_seq') WHERE item_id=$1", packaged),
    ] {
        tx.batch_execute("SAVEPOINT assembly_refusal").await.unwrap();
        tx.execute(sql, &[&item]).await.unwrap();
        assert!(migration::migrate(&tx.uncached()).await.is_err(), "{sql}");
        tx.batch_execute("ROLLBACK TO SAVEPOINT assembly_refusal").await.unwrap();
    }
    tx.batch_execute("SAVEPOINT terminal_member").await.unwrap();
    assert_eq!(repairable_ship::terminalize(&tx, &[(member, None)], &[Status::AwaitingPayment], Status::Abandoned, 3).await.unwrap(), vec![member]);
    assert!(migration::migrate(&tx.uncached()).await.is_err());
    tx.batch_execute("ROLLBACK TO SAVEPOINT terminal_member; SAVEPOINT unknown_category").await.unwrap();
    tx.batch_execute("ALTER TABLE sde.inv_types ALTER COLUMN category_id DROP NOT NULL").await.unwrap();
    tx.execute("UPDATE sde.inv_types SET category_id=NULL WHERE type_id=$1", &[&hull]).await.unwrap();
    assert!(migration::migrate(&tx.uncached()).await.is_err());
    tx.batch_execute("ROLLBACK TO SAVEPOINT unknown_category; SAVEPOINT empty_sde").await.unwrap();
    tx.execute("DELETE FROM game.repairable_recovery_groups", &[]).await.unwrap();
    tx.execute("DELETE FROM game.ship_kill_counts", &[]).await.unwrap();
    tx.execute("DELETE FROM game.items WHERE item_id<>$1", &[&packaged]).await.unwrap();
    tx.batch_execute("ALTER TABLE sde.inv_types RENAME TO assembly_saved_types; CREATE TABLE sde.inv_types (LIKE sde.assembly_saved_types)").await.unwrap();
    assert!(migration::migrate(&tx.uncached()).await.is_err());
    tx.execute("DELETE FROM game.ship_assembly_cutover_complete", &[]).await.unwrap();
    assert!(migration::migrate(&tx.uncached()).await.is_err());
    tx.execute("DELETE FROM game.items WHERE item_id=$1", &[&packaged]).await.unwrap();
    tx.batch_execute("DROP TABLE sde.inv_types").await.unwrap();
    migration::migrate(&tx.uncached()).await.unwrap();
    migration::migrate(&tx.uncached()).await.unwrap();
    tx.batch_execute("ROLLBACK TO SAVEPOINT empty_sde; SAVEPOINT missing_marker").await.unwrap();
    tx.execute("DELETE FROM game.ship_assembly_cutover_complete", &[]).await.unwrap();
    assert!(apply(&tx, GAME_SCHEMA, &off, "ignored").await.is_err());
    assert_eq!(tx.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&a]).await.unwrap().get::<_, Option<i64>>("ship_assembly_id"), Some(life_a));
    assert_eq!(rows(&tx.uncached()).await, 1);
    tx.batch_execute("ROLLBACK TO SAVEPOINT missing_marker; SAVEPOINT missing_sequence; DROP SEQUENCE game.ship_assembly_id_seq CASCADE").await.unwrap();
    assert!(migration::validate(&tx.uncached()).await.is_err());
    tx.batch_execute("ROLLBACK TO SAVEPOINT missing_sequence").await.unwrap();
    tx.batch_execute("SAVEPOINT missing_column; ALTER TABLE game.items DROP COLUMN ship_assembly_id CASCADE").await.unwrap();
    assert!(migration::validate(&tx.uncached()).await.is_err());
    tx.batch_execute("ROLLBACK TO SAVEPOINT missing_column").await.unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(rows(&db).await, before);
}
