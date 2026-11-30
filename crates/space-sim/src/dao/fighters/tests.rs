//! Guarded roster, slot-resource, custody and irreversible-loss persistence.
use infinity_storage::dao::fighters::*;

async fn squadron(client: &impl infinity_storage::Executor, item: i64) {
    client.execute("INSERT INTO game.lua_content_versions (namespace, version, schema_version, compiler_identity, fingerprint) VALUES ('fighters','1/digest',1,'fighters-policy-v1',decode(repeat('00',32),'hex')) ON CONFLICT DO NOTHING", &[]).await.unwrap();
    insert(client, &Squadron { item_id: item, content_namespace: "fighters".into(), content_version: "1/digest".into(), roster_generation: 1, controller_ship_id: None, controller_character_id: None, control_epoch: 0, state: "READY".into(), revision: 0 }).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn roster_resource_custody_and_loss_writes_are_guarded() {
    let cfg = crate::tests::database::test_database();
    let (mut client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move { connection.await.unwrap(); });
    let mut tx = client.transaction().await.unwrap();
    let carrier = infinity_storage::dao::items::creation::positioned(&tx, 1, 1, 1, [0.0; 3]).await.unwrap();
    let item = infinity_storage::dao::items::creation::positioned(&tx, 1, 1, 1, [0.0; 3]).await.unwrap();
    squadron(&tx, item).await;

    let bound = bind(&tx, item, 0, Some(carrier), Some(8), 1, "LAUNCHING").await.unwrap().unwrap();
    assert_eq!((bound.control_epoch, bound.revision), (1, 1));
    assert!(bind(&tx, item, 0, None, None, 2, "EMPTY").await.unwrap().is_none());
    assert_eq!(read(&tx, item).await.unwrap().unwrap().controller_ship_id, Some(carrier));
    let issuance = members::reserve_incarnations(&tx, item, 1, bound.revision, 2).await.unwrap().unwrap();
    assert_eq!((issuance.first, issuance.count, issuance.squadron_revision), (1, 2, 2));
    assert!(members::reserve_incarnations(&tx, item, 1, bound.revision, 1).await.unwrap().is_none());

    let member = members::Member { squadron_id: item, roster_generation: 1, ordinal: 0, member_incarnation: 1, shield: 0.5, checkpoint_revision: 0 };
    members::insert(&tx, &member).await.unwrap();
    assert_eq!(members::checkpoint(&tx, &member).await.unwrap().unwrap().checkpoint_revision, 1);
    assert!(members::checkpoint(&tx, &member).await.unwrap().is_none());
    losses::settle(&tx, &losses::Loss { squadron_id: item, roster_generation: 1, member_incarnation: 1, ordinal: 0, settled_at: 1 }).await.unwrap();
    assert!(members::checkpoint(&tx, &members::Member { checkpoint_revision: 1, shield: 0.25, ..member.clone() }).await.unwrap().is_none());
    assert!(losses::settled(&tx, item, 1, 1).await.unwrap());
    let second = members::Member { ordinal: 1, member_incarnation: 2, shield: 1.0, checkpoint_revision: 0, ..member.clone() };
    members::insert(&tx, &second).await.unwrap();
    assert_eq!(members::checkpoint(&tx, &second).await.unwrap().unwrap().checkpoint_revision, 1);
    assert_eq!(members::checkpoint(&tx, &members::Member { checkpoint_revision: 1, shield: 0.4, ..second.clone() }).await.unwrap().unwrap().checkpoint_revision, 2);
    losses::settle(&tx, &losses::Loss { squadron_id: item, roster_generation: 1, member_incarnation: 2, ordinal: 1, settled_at: 2 }).await.unwrap();
    assert!(losses::settled(&tx, item, 1, 1).await.unwrap() && losses::settled(&tx, item, 1, 2).await.unwrap());
    assert!(members::checkpoint(&tx, &members::Member { checkpoint_revision: 2, shield: 0.2, ..second.clone() }).await.unwrap().is_none());
    let save = tx.savepoint("duplicate_incarnation").await.unwrap();
    assert!(members::insert(&save, &members::Member { ordinal: 2, ..second }).await.is_err());
    save.rollback().await.unwrap();

    let ability = abilities::Ability { squadron_id: item, slot: 0, incarnation: 1, revision: 0 };
    abilities::insert(&tx, &ability).await.unwrap();
    let advance = ability.clone();
    assert_eq!(abilities::advance(&tx, &advance).await.unwrap().unwrap().revision, 1);
    assert!(abilities::advance(&tx, &advance).await.unwrap().is_none());
    let resource = abilities::MemberAbility { squadron_id: item, roster_generation: 1, member_incarnation: 1, slot: 0, remaining: Some(3), cooldown_start: Some(10), cooldown_end: Some(20) };
    assert_eq!(abilities::insert_member_states(&tx, &[resource.clone()]).await.unwrap(), 1);
    assert_eq!(abilities::member_states(&tx, item, 1).await.unwrap(), vec![resource]);
    assert_eq!(members::remove(&tx, item, 1, 0, 1, 1).await.unwrap(), 1);
    assert!(abilities::member_states(&tx, item, 1).await.unwrap().is_empty());
    let moved = members::reserve_incarnations(&tx, item, 1, issuance.squadron_revision, 1).await.unwrap().unwrap();
    let transient = members::Member { squadron_id: item, roster_generation: 1, ordinal: 2, member_incarnation: moved.first, shield: 0.7, checkpoint_revision: 0 };
    members::insert(&tx, &transient).await.unwrap();
    assert_eq!(members::remove(&tx, item, 1, 2, moved.first, 0).await.unwrap(), 1);
    let next = members::reserve_incarnations(&tx, item, 1, moved.squadron_revision, 1).await.unwrap().unwrap();
    assert_eq!(next.first, moved.first + 1, "a transferred member's incarnation must not be reused");
    // A duplicate row aborts only its own savepoint, not the surrounding transaction.
    let save = tx.savepoint("duplicate_slot").await.unwrap();
    assert!(abilities::insert(&save, &ability).await.is_err());
    save.rollback().await.unwrap();
    assert_eq!(abilities::insert(&tx, &abilities::Ability { squadron_id: i64::MAX, ..ability }).await.unwrap(), 0);

    let save = tx.savepoint("legacy_fighter").await.unwrap();
    save.batch_execute("ALTER TABLE game.fighter_ability_states ADD COLUMN remaining bigint").await.unwrap();
    let error = save.batch_execute(include_str!("../../../sql/game_schema.sql")).await.unwrap_err();
    assert!(error.as_db_error().unwrap().message().contains("fighter provenance conversion requires original member state"));
    save.rollback().await.unwrap();
    assert!(read(&tx, item).await.unwrap().is_some());
    // The loss path itself must clear the destroyed squadron's tube binding,
    // keep the surviving controller and keep the irreversible receipt.
    tubes::insert(&tx, &tubes::Tube { controller_ship_id: carrier, tube_flag: 0, squadron_id: Some(item), class: "LIGHT".into(), task: Some("launch".into()), phase: "LAUNCHING".into(), generation: 1, started_at: Some(1), deadline: Some(2), revision: 0 }).await.unwrap();
    infinity_storage::dao::items::ship::delete_lost(&tx, item, &[]).await.unwrap();
    let tube = &tubes::list(&tx, carrier).await.unwrap()[0];
    assert!(tube.squadron_id.is_none() && tube.phase == "EMPTY");
    let changed = tubes::advance(&tx, &tubes::Tube { class: "HEAVY".into(), ..tube.clone() }).await.unwrap().unwrap();
    assert_eq!(changed.class, "HEAVY");
    assert_eq!(tubes::list(&tx, carrier).await.unwrap()[0].class, "HEAVY");
    assert_eq!(tx.query_opt("SELECT item_id FROM game.items WHERE item_id=$1", &[&carrier]).await.unwrap().unwrap().get::<_, i64>("item_id"), carrier);
    assert!(read(&tx, item).await.unwrap().is_none() && losses::settled(&tx, item, 1, 1).await.unwrap());
    tx.rollback().await.unwrap();
}
