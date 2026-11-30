//! Cargo checkpoint batches preserve conditional identity and deletion replay.
use super::*;
use crate::space::combat::cargo::{self, Debit};

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn cargo_checkpoint_batch_replays_deletions_and_rejects_stale_identity() {
    crate::tests::init_config();
    let cfg = crate::tests::database::test_database();
    let db = crate::db::Db::connect(&cfg).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let fuel = sde.types.iter().find(|ty| ty.group_id == Some(GROUP_ICE_PRODUCT)).unwrap().type_id;
    let (mut client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let driver = tokio::spawn(async move { connection.await.unwrap(); });
    let tx = client.transaction().await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let (owner, ship) = (-9101_i64, -9102_i64);
        let first = infinity_storage::dao::items::transfers::insert(&tx, fuel, owner, ship, FLAG_CARGO, 2).await.unwrap();
        let second = infinity_storage::dao::items::transfers::insert(&tx, fuel, owner, ship, FLAG_CARGO, 5).await.unwrap();
        let items = load_items(&tx, &sde, ItemQuery::Location(ship)).await.unwrap();
        let changes = plan(&[(fuel, 4)], &items, &[], &sde, owner,
            crate::services::inventory::fuel::HoldOrder::ClientDefault).unwrap();
        let debits: Vec<_> = items.iter().filter_map(|item| changes.get(&item.item_id).map(|change| Debit {
            generation: 1, before: item.clone(), remaining: change.quantity.unwrap_or(0),
        })).collect();
        cargo::settle(&tx, &debits).await.unwrap();
        cargo::settle(&tx, &debits).await.unwrap();
        let remaining = load_items(&tx, &sde, ItemQuery::Location(ship)).await.unwrap();
        assert_eq!(remaining.iter().map(|item| (item.item_id, item.quantity)).collect::<Vec<_>>(), vec![(second, 3)]);
        assert!(load_items(&tx, &sde, ItemQuery::Id(first)).await.unwrap().is_empty());

        let third = infinity_storage::dao::items::transfers::insert(&tx, fuel, owner, ship, FLAG_CARGO, 5).await.unwrap();
        let third_item = load_items(&tx, &sde, ItemQuery::Id(third)).await.unwrap().remove(0);
        let good = Debit { generation: 1, before: third_item, remaining: 4 };
        let mut wrong_owner = debits.iter().find(|debit| debit.before.item_id == second).unwrap().clone();
        wrong_owner.before.owner_id -= 1;
        wrong_owner.remaining = 2;
        assert!(cargo::settle(&tx, &[wrong_owner, good.clone()]).await.is_err());
        let mut below_target = debits.iter().find(|debit| debit.before.item_id == second).unwrap().clone();
        below_target.remaining = 4;
        assert!(cargo::settle(&tx, &[below_target, good]).await.is_err());
        assert_eq!(load_items(&tx, &sde, ItemQuery::Id(second)).await.unwrap()[0].quantity, 3);
        assert_eq!(load_items(&tx, &sde, ItemQuery::Id(third)).await.unwrap()[0].quantity, 5);
    }).await;
    let cleanup = tx.rollback().await;
    drop(client);
    let driver_result = driver.await;
    if let Err(error) = result {
        if cleanup.is_err() || driver_result.is_err() { eprintln!("cargo checkpoint fixture cleanup failed"); }
        std::panic::resume_unwind(error);
    }
    cleanup.unwrap();
    driver_result.unwrap();
}
