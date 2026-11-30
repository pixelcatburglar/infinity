//! Ship-carrier clone persistence and vat arrival receipts on a dedicated database.
use infinity_storage::dao::characters::clones::*;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn ship_clones_keep_carrier_identity_and_restrict_hull_delete() {
    let mut client = crate::dao::tests::native_client().await;
    let mut tx = client.transaction().await.unwrap();
    // The location_kind column add must be safe on an already migrated database.
    tx.execute("ALTER TABLE game.jump_clones ADD COLUMN IF NOT EXISTS location_kind text NOT NULL DEFAULT 'station'", &[]).await.unwrap();
    let owner: i64 = tx.query_one("SELECT nextval('game.items_item_id_seq') AS id", &[]).await.unwrap().get("id");
    let carrier: i64 = tx.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES (1,$1,1,0,1,true) RETURNING item_id", &[&owner]).await.unwrap().get("item_id");
    assert_eq!(create(&tx, owner, 1).await.unwrap().kind, CloneLocation::Station);
    let save = tx.savepoint("null_carrier").await.unwrap();
    assert!(save.execute("INSERT INTO game.jump_clones (owner_id, location_id, location_kind, carrier_ship_id) VALUES ($1,$2,'ship',NULL)", &[&owner, &carrier]).await.is_err());
    save.rollback().await.unwrap();
    let save = tx.savepoint("missing_carrier").await.unwrap();
    assert!(create_on_ship(&save, owner, carrier + 9).await.is_err());
    save.rollback().await.unwrap();
    let carried = create_on_ship(&tx, owner, carrier).await.unwrap();
    assert_eq!((carried.kind, carried.location_id), (CloneLocation::Ship, carrier));
    assert_eq!(carrier_clones(&tx, &[carrier]).await.unwrap()[0].clone_id, carried.clone_id);
    assert_eq!(clones(&tx, owner).await.unwrap().len(), 2);
    let save = tx.savepoint("carrier_restrict").await.unwrap();
    assert!(save.execute("DELETE FROM game.items WHERE item_id=$1", &[&carrier]).await.is_err());
    save.rollback().await.unwrap();
    assert_eq!(destroy(&tx, carried.clone_id, owner).await.unwrap(), 1);
    assert_eq!(tx.execute("DELETE FROM game.items WHERE item_id=$1", &[&carrier]).await.unwrap(), 1);
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn arrival_receipt_requires_the_current_capsule_and_follows_its_deletion() {
    let mut client = crate::dao::tests::native_client().await;
    let tx = client.transaction().await.unwrap();
    let account: i64 = tx.query_one("INSERT INTO game.accounts (user_name,password_hash,role) VALUES ('arrival-fixture-' || nextval('game.accounts_user_id_seq')::text,$1,0) RETURNING user_id", &[&&b"fixture"[..]]).await.unwrap().get("user_id");
    let character: i64 = tx.query_one("INSERT INTO game.characters (user_id,name,race_id,bloodline_id,gender_id,corporation_id) VALUES ($1,'arrival-fixture-' || nextval('game.characters_character_id_seq')::text,1,1,1,1) RETURNING character_id", &[&account]).await.unwrap().get("character_id");
    let capsule: i64 = tx.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES (1,$1,1,0,1,true) RETURNING item_id", &[&character]).await.unwrap().get("item_id");
    let target = create(&tx, character, 1).await.unwrap().clone_id;
    let arrival = ArrivalRow { character_id: character, capsule_id: capsule, source_capsule_id: capsule + 9, kind: ArrivalKind::Vat { target_clone_id: target }, carrier_ship_id: capsule + 7, solar_system_id: 7, x: 1.0, y: 2.0, z: 3.0, created_at: 11 };
    record_arrival(&tx, &arrival).await.unwrap();
    // The receipt is inadmissible while the character does not board its capsule.
    assert!(current_arrival(&tx, character).await.unwrap().is_none());
    tx.execute("UPDATE game.characters SET ship_id=$2, station_id=NULL, solar_system_id=$3 WHERE character_id=$1", &[&character, &capsule, &arrival.solar_system_id]).await.unwrap();
    assert_eq!(current_arrival(&tx, character).await.unwrap().unwrap().capsule_id, capsule);
    // Replacing the receipt keeps the newer evidence; boarding a different ship voids it.
    record_arrival(&tx, &ArrivalRow { created_at: 12, ..arrival }).await.unwrap();
    assert_eq!(current_arrival(&tx, character).await.unwrap().unwrap().created_at, 12);
    tx.execute("UPDATE game.characters SET ship_id=$2 WHERE character_id=$1", &[&character, &(capsule + 9)]).await.unwrap();
    assert!(current_arrival(&tx, character).await.unwrap().is_none());
    assert_eq!(tx.execute("DELETE FROM game.items WHERE item_id=$1", &[&capsule]).await.unwrap(), 1);
    assert!(tx.query_opt("SELECT 1 FROM game.clone_arrivals WHERE character_id=$1", &[&character]).await.unwrap().is_none(), "deleting the capsule cascades its receipt");
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn recloner_receipt_consumes_once_and_a_repeat_does_not() {
    let mut client = crate::dao::tests::native_client().await;
    let tx = client.transaction().await.unwrap();
    let account: i64 = tx.query_one("INSERT INTO game.accounts (user_name,password_hash,role) VALUES ('recloner-receipt-' || nextval('game.accounts_user_id_seq')::text,$1,0) RETURNING user_id", &[&&b"fixture"[..]]).await.unwrap().get("user_id");
    let character: i64 = tx.query_one("INSERT INTO game.characters (user_id,name,race_id,bloodline_id,gender_id,corporation_id) VALUES ($1,'recloner-receipt-' || nextval('game.characters_character_id_seq')::text,1,1,1,1) RETURNING character_id", &[&account]).await.unwrap().get("character_id");
    let capsule: i64 = tx.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES (1,$1,7,0,1,true) RETURNING item_id", &[&character]).await.unwrap().get("item_id");
    let created_at = 11;
    let deadline = created_at + 60_000;
    let arrival = ArrivalRow {
        character_id: character, capsule_id: capsule, source_capsule_id: capsule + 9,
        kind: ArrivalKind::Recloner { protection_until: deadline, consumed: false, action: None },
        carrier_ship_id: capsule + 7, solar_system_id: 7, x: 1.0, y: 2.0, z: 3.0, created_at,
    };
    record_arrival(&tx, &arrival).await.unwrap();
    tx.execute("UPDATE game.characters SET ship_id=$2, station_id=NULL, solar_system_id=$3 WHERE character_id=$1", &[&character, &capsule, &arrival.solar_system_id]).await.unwrap();
    let identity = ArrivalIdentity { character, capsule, source_capsule: capsule + 9, created_at };
    assert!(consume_arrival(&tx, identity, 7, deadline, 5).await.unwrap(), "the first matching action consumes the receipt");
    let consumed = arrival_by_identity(&tx, identity).await.unwrap().unwrap();
    assert_eq!(consumed.kind, ArrivalKind::Recloner { protection_until: deadline, consumed: true, action: Some(5) });
    assert!(!consume_arrival(&tx, identity, 7, deadline, 6).await.unwrap(), "a second action does not consume the receipt again");
    assert_eq!(arrival_by_identity(&tx, identity).await.unwrap().unwrap().kind, consumed.kind, "the first token remains the only consumption");
    tx.rollback().await.unwrap();
}

