use super::*;
use super::super::CloneEffect;
use crate::services::tests::fixture;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn carrier_cleanup_rolls_back_and_posts_one_persistent_notice() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = fixture::create(&db).await.unwrap();
    let other = fixture::create(&db).await.unwrap();
    let (client, _peer) = crate::services::tests::client(db.clone(), fixture.character).await;
    let owner = fixture.character;
    let ship = client.sde.types.iter().find(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP)).expect("ship").type_id;
    let first: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,1,0,1,true) RETURNING item_id", &[&ship, &owner]).await.unwrap().get("item_id");
    let second: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,1,0,1,true) RETURNING item_id", &[&ship, &other.character]).await.unwrap().get("item_id");
    let first_clone = fixture::carried_clone(&db, &client.sde, other.character, first).await;
    let second_clone = fixture::carried_clone(&db, &client.sde, owner, second).await;
    let scenario = crate::tests::catch_scenario(async {
        let prepared = std::sync::Arc::new(CarrierPreparation::capture_tx(&db, &client.sde, &[second, first, first]).await.unwrap());
        assert!(prepared.character_ids().windows(2).all(|pair| pair[0] < pair[1]));
        assert!(prepared.item_requests().windows(2).all(|pair| pair[0].item_id < pair[1].item_id));
        let before = (fixture::carried_snapshot(&db, first_clone).await, fixture::carried_snapshot(&db, second_clone).await);
        let failed = db.transaction(|tx, outbox: &mut Outbox<CloneEffect>| {
            let (prepared, sde) = (std::sync::Arc::clone(&prepared), std::sync::Arc::clone(&client.sde));
            Box::pin(async move { cleanup_carried(tx, outbox, &sde, &prepared).await?; Err::<(), CallError>(notify_error(infinity_core::messages::JUMP_CLONE_NOT_FOUND)) })
        }, |_, _| async { Ok(()) }).await;
        assert!(failed.is_err());
        assert_eq!((fixture::carried_snapshot(&db, first_clone).await, fixture::carried_snapshot(&db, second_clone).await), before);
        db.transaction(|tx, outbox: &mut Outbox<CloneEffect>| {
            let (prepared, sde) = (std::sync::Arc::clone(&prepared), std::sync::Arc::clone(&client.sde));
            Box::pin(async move { cleanup_carried(tx, outbox, &sde, &prepared).await })
        }, |_, _| async { Ok(()) }).await.unwrap();
        fixture::assert_consumed(&before.0, &fixture::carried_snapshot(&db, first_clone).await, owner, None, first_clone.implant_type, first);
        fixture::assert_consumed(&before.1, &fixture::carried_snapshot(&db, second_clone).await, other.character, None, second_clone.implant_type, second);
    }).await;
    fixture::cleanup_carried(&db, first_clone).await;
    fixture::cleanup_carried(&db, second_clone).await;
    fixture::cleanup(&db, other).await.unwrap();
    fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
}
async fn cleanup_carried(tx: &(impl infinity_storage::Executor + ?Sized), outbox: &mut Outbox<CloneEffect>, sde: &infinity_sde::Sde, prepared: &CarrierPreparation) -> Result<(), CallError> {
    for character in prepared.character_ids() { infinity_storage::dao::characters::clones::lock_character(tx, *character).await.map_err(db_err)?.ok_or_else(|| notify_error(infinity_core::messages::JUMP_CLONE_NOT_FOUND))?; }
    let locked = infinity_service::items::custody::lock_items(tx, sde, prepared.item_requests(), &[]).await?;
    destroy_carried_tx(tx, outbox, sde, prepared, &locked, CarrierCloneLoss::HostLost, 1).await
}
