use super::*;
use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod};
use std::sync::{Arc, atomic::{AtomicI64, AtomicU64, Ordering}};
use tokio_postgres::NoTls;


#[test]
fn retry_budget_stays_one_retry() {
    assert_eq!(MAX_TRANSACTION_RETRIES, 1);
}

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database"]
async fn loss_tolerant_commit_scopes_off_per_attempt_and_restores() {
    const META: &str = "SELECT pg_backend_pid() AS pid, current_setting('synchronous_commit') AS sc";
    const MARKERS: &str = "SELECT count(*) AS n FROM async_commit_marker";
    let manager = Manager::from_config(crate::tests::database::test_database().to_pg_config().unwrap(), NoTls, ManagerConfig { recycling_method: RecyclingMethod::Verified });
    let pool = Pool::builder(manager).max_size(1).runtime(deadpool_postgres::Runtime::Tokio1).build().unwrap();
    let connect = |loss_tolerant_async_commit| Db { pool: pool.clone(), online: Arc::new(AtomicI64::new(0)), progress_registry: Arc::new(crate::progress::Registry::default()), loss_tolerant_async_commit, #[cfg(all(test, any(feature = "tests-storage", feature = "tests-ships")))] commit_result: None };
    let db = connect(true);
    db.execute("CREATE TEMPORARY TABLE async_commit_marker (n int)", &[]).await.unwrap();
    let row = db.query_one(META, &[]).await.unwrap();
    let (pid, baseline): (i32, String) = (row.get("pid"), row.get("sc"));
    assert_ne!(baseline, "off", "dedicated test database must not already run asynchronous commit");
    db.transaction::<_, _, Error, (), _, _, _>(|tx, _| { let baseline = baseline.clone(); Box::pin(async move {
        let row = tx.query_one(META, &[]).await.unwrap();
        assert_eq!((row.get::<_, i32>("pid"), row.get::<_, String>("sc")), (pid, baseline));
        Ok::<(), Error>(())
    }) }, |(), ()| async { Ok(()) }).await.unwrap();
    db.transaction_with_commit::<_, _, Error, (), _, _, _>(CommitMode::LossTolerant, |tx, _| Box::pin(async move {
        assert_eq!(tx.query_one(META, &[]).await.unwrap().get::<_, String>("sc"), "off");
        tx.execute("INSERT INTO async_commit_marker VALUES (1)", &[]).await.unwrap();
        Ok::<(), Error>(())
    }), |(), ()| async { Ok(()) }).await.unwrap();
    let row = db.query_one(META, &[]).await.unwrap();
    assert_eq!((row.get::<_, i32>("pid"), row.get::<_, String>("sc").as_str()), (pid, baseline.as_str()));
    assert_eq!(db.query_one(MARKERS, &[]).await.unwrap().get::<_, i64>("n"), 1);
    let failed = db.transaction_with_commit::<_, _, Error, (), _, _, _>(CommitMode::LossTolerant, |tx, _| Box::pin(async move {
        assert_eq!(tx.query_one(META, &[]).await.unwrap().get::<_, String>("sc"), "off");
        tx.execute("INSERT INTO async_commit_marker VALUES (2)", &[]).await.unwrap();
        Err(Error::InvalidItemLockRequest("forced rollback"))
    }), |(), ()| async { Ok(()) }).await;
    assert!(matches!(failed, Err(Error::InvalidItemLockRequest(_))));
    let row = db.query_one(META, &[]).await.unwrap();
    assert_eq!((row.get::<_, i32>("pid"), row.get::<_, String>("sc").as_str()), (pid, baseline.as_str()));
    assert_eq!(db.query_one(MARKERS, &[]).await.unwrap().get::<_, i64>("n"), 1);
    let (attempts, dispatched) = (AtomicU64::new(0), AtomicU64::new(0));
    db.transaction_with_commit::<_, _, Error, (), _, _, _>(CommitMode::LossTolerant, |tx, _| {
        let attempt = attempts.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            assert_eq!(tx.query_one(META, &[]).await.unwrap().get::<_, String>("sc"), "off");
            if attempt == 0 { return Err(Error::StaleSnapshot("forced retry")); }
            tx.execute("INSERT INTO async_commit_marker VALUES (3)", &[]).await.unwrap();
            Ok::<(), Error>(())
        })
    }, |(), ()| { dispatched.fetch_add(1, Ordering::Relaxed); async { Ok(()) } }).await.unwrap();
    assert_eq!((attempts.into_inner(), dispatched.into_inner()), (2, 1));
    assert_eq!(db.query_one(MARKERS, &[]).await.unwrap().get::<_, i64>("n"), 2);
    connect(false).transaction_with_commit::<_, _, Error, (), _, _, _>(CommitMode::LossTolerant, |tx, _| { let baseline = baseline.clone(); Box::pin(async move {
        assert_eq!(tx.query_one(META, &[]).await.unwrap().get::<_, String>("sc"), baseline);
        Ok::<(), Error>(())
    }) }, |(), ()| async { Ok(()) }).await.unwrap();
    db.execute("DROP TABLE async_commit_marker", &[]).await.unwrap();
}

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database"]
async fn managed_commit_result_releases_on_decision_drop_and_deadline() {
    use infinity_service::call::CallError;
    let manager = Manager::from_config(crate::tests::database::test_database().to_pg_config().unwrap(), NoTls, ManagerConfig { recycling_method: RecyclingMethod::Verified });
    let pool = Pool::builder(manager).max_size(1).runtime(deadpool_postgres::Runtime::Tokio1).build().unwrap();
    let ordinary = Db { pool: pool.clone(), online: Arc::new(AtomicI64::new(0)), progress_registry: Arc::new(crate::progress::Registry::default()), loss_tolerant_async_commit: true, commit_result: None };
    ordinary.execute("CREATE TEMPORARY TABLE commit_result_marker (n int)", &[]).await.unwrap();
    let (controlled, control) = ordinary.with_commit_result_control();
    let count = || async { ordinary.query_one("SELECT count(*) AS n FROM commit_result_marker", &[]).await.unwrap().get::<_, i64>("n") };
    let mut gate = control.arm_next_commit(tokio::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
    let owner = tokio::spawn({ let controlled = controlled.clone(); async move { controlled.transaction::<_, _, Error, (), _, _, _>(|tx, _| Box::pin(async move { tx.execute("INSERT INTO commit_result_marker VALUES (1)", &[]).await.map_err(Error::from)?; Ok(()) }), |(), ()| async { Ok(()) }).await } });
    gate.committed().await.unwrap();
    assert_eq!(count().await, 1);
    assert_eq!(ordinary.query_one("SELECT 1 AS n", &[]).await.unwrap().get::<_, i32>("n"), 1);
    gate.deliver().await.unwrap();
    owner.await.unwrap().unwrap();
    let mut lost = control.arm_next_commit(tokio::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
    let dispatched = Arc::new(AtomicU64::new(0));
    let losing = tokio::spawn({ let (controlled, dispatched) = (controlled.clone(), Arc::clone(&dispatched)); async move { controlled.transaction::<_, _, Error, (), _, _, _>(|tx, _| Box::pin(async move { tx.execute("INSERT INTO commit_result_marker VALUES (2)", &[]).await.map_err(Error::from)?; Ok(()) }), |(), ()| { dispatched.fetch_add(1, Ordering::Relaxed); async { Ok(()) } }).await } });
    lost.committed().await.unwrap();
    lost.lose_result().await.unwrap();
    let lost_result = losing.await.unwrap();
    assert!(matches!(lost_result, Err(Error::CommitResultLost)));
    let typed = CallError::from(Error::CommitResultLost);
    assert!(!typed.is_retryable_transaction());
    assert_eq!(dispatched.load(Ordering::Relaxed), 0);
    assert_eq!(count().await, 2);
    let mut armed = control.arm_next_commit(tokio::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
    controlled.transaction::<_, _, Error, (), _, _, _>(|_, _| Box::pin(async { Err(Error::InvalidItemLockRequest("rollback before commit")) }), |(), ()| async { Ok(()) }).await.unwrap_err();
    let continued = tokio::spawn({ let controlled = controlled.clone(); async move { controlled.transaction::<_, _, Error, (), _, _, _>(|tx, _| Box::pin(async move { tx.execute("INSERT INTO commit_result_marker VALUES (3)", &[]).await.map_err(Error::from)?; Ok(()) }), |(), ()| async { Ok(()) }).await } });
    armed.committed().await.unwrap();
    armed.deliver().await.unwrap();
    continued.await.unwrap().unwrap();
    let mut claimed = control.arm_next_commit(tokio::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
    let released = tokio::spawn({ let controlled = controlled.clone(); async move { controlled.transaction::<_, _, Error, (), _, _, _>(|tx, _| Box::pin(async move { tx.execute("INSERT INTO commit_result_marker VALUES (4)", &[]).await.map_err(Error::from)?; Ok(()) }), |(), ()| async { Ok(()) }).await } });
    claimed.committed().await.unwrap();
    drop(claimed);
    released.await.unwrap().unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut expired = control.arm_next_commit(deadline).unwrap();
    let late_dispatched = Arc::new(AtomicU64::new(0));
    let late = tokio::spawn({ let (controlled, late_dispatched) = (controlled.clone(), Arc::clone(&late_dispatched)); async move {
        let result = controlled.transaction::<_, _, Error, (), _, _, _>(|tx, _| Box::pin(async move { tx.execute("INSERT INTO commit_result_marker VALUES (5)", &[]).await.map_err(Error::from)?; Ok(()) }), |(), ()| { late_dispatched.fetch_add(1, Ordering::Relaxed); async { Ok(()) } }).await;
        (tokio::time::Instant::now(), result)
    } });
    expired.committed().await.unwrap();
    assert_eq!(count().await, 5);
    let (completed_at, result) = tokio::time::timeout_at(deadline + std::time::Duration::from_secs(5), late).await.expect("managed commit owner did not release").unwrap();
    assert!(completed_at >= deadline);
    result.unwrap();
    assert_eq!(late_dispatched.load(Ordering::Relaxed), 1);
    drop(expired);
    let old = control.arm_next_commit(tokio::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
    drop(old);
    let mut fresh = control.arm_next_commit(tokio::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
    let isolated = tokio::spawn({ let controlled = controlled.clone(); async move { controlled.transaction::<_, _, Error, (), _, _, _>(|tx, _| Box::pin(async move { tx.execute("INSERT INTO commit_result_marker VALUES (6)", &[]).await.map_err(Error::from)?; Ok(()) }), |(), ()| async { Ok(()) }).await } });
    fresh.committed().await.unwrap();
    fresh.deliver().await.unwrap();
    isolated.await.unwrap().unwrap();
    assert_eq!(count().await, 6);
    ordinary.execute("DROP TABLE commit_result_marker", &[]).await.unwrap();
}
