use super::*;
use std::sync::atomic::AtomicBool;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and exploration schema"]
async fn later_endpoint_failure_rolls_back_entire_batch_without_dispatch() {
    let mut config = crate::tests::database::test_database();
    config.schema_on_start = false;
    let db = Db::connect(&config).await.expect("database pool");
    let system = i64::MIN;
    assert!(infinity_storage::dao::exploration::sites(&db, system).await.unwrap().is_empty());
    let mut taken = HashSet::new();
    let ids = infinity_storage::dao::exploration::reserve_site_ids(&db, 4).await.unwrap();
    let mut site = |id| new_site(id, system, [0.0; 3], Kind::Signature, STRENGTH_WORMHOLE, WORMHOLE_SCAN_EASE, &mut taken);
    let a = site(ids[0]);
    let b = site(ids[1]);
    let c = site(ids[2]);
    let mut d = site(ids[3]);
    d.target = "invalid\0target".into();
    let pairs = vec![(a, b), (c, d)];
    let dispatched = AtomicBool::new(false);
    let result: Result<(), CallError> = db.transaction(
        |tx, outbox: &mut Outbox<Vec<(Site, Site)>>| {
            let pairs = pairs.clone();
            Box::pin(async move { save_pairs(tx, outbox, pairs).await })
        },
        |(), _: Outbox<Vec<(Site, Site)>>| async {
            dispatched.store(true, Ordering::Relaxed);
            Ok(())
        },
    ).await;
    assert!(result.is_err());
    assert!(!dispatched.load(Ordering::Relaxed));
    assert!(infinity_storage::dao::exploration::sites(&db, system).await.unwrap().is_empty());
}
