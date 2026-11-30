//! The unavailable-policy receipt cannot become an award during reconciliation.
use super::*;

#[test]
fn unavailable_receipt_requires_exact_unavailable_decision() {
    let plan = Plan::Unavailable;
    let receipt = KillmarkReceipt { policy: None, candidate: None, award: Award::NoAward(NoAward::Unavailable) };
    assert!(plan.valid_receipt(&receipt));
    let changed = KillmarkReceipt { award: Award::Applied { before: 0, after: 1 }, ..receipt };
    assert!(!plan.valid_receipt(&changed));
    assert!(!Plan::Unprepared.valid_receipt(&changed));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn optional_absent_and_required_overlap_keep_original_lock_contract() {
    use crate::services::tests::fixture::{create_ship, cleanup_ship, ShipLocation};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = std::sync::Arc::new(crate::sde::load(&db).await.unwrap());
    let hull = sde.types.iter().find(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP)).unwrap().type_id;
    let system = sde.map.systems().next().unwrap().solar_system_id;
    let fixture = create_ship(&db, hull, ShipLocation::Space { system }, &[]).await.unwrap();
    let missing: i64 = db.query_one("SELECT nextval('game.items_item_id_seq') AS id", &[]).await.unwrap().get("id");
    let ship = fixture.ship;
    let result = crate::tests::catch_scenario(async {
        for candidate in [missing, ship] {
            db.transaction(|tx, _: &mut ()| {
                let sde = sde.clone();
                Box::pin(async move {
                    let locks = crate::services::ship::loss::lock_loss_items(tx, &sde, ship, None, None, Some(candidate), None, &[]).await?.unwrap().locks;
                    assert!(locks.is_write_locked(ship));
                    assert!(locks.has_update_intent(candidate));
                    assert_eq!(locks.is_write_locked(candidate), candidate == ship);
                    Ok::<_, CallError>(())
                })
            }, |(), ()| async move { Ok(()) }).await.unwrap();
        }
    }).await;
    cleanup_ship(&db, None, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
