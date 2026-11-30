//! Real-database coverage: each timed category records exactly once per
//! completed operation, warnings name the external call site, and a real
//! window rollover logs the collected summary.
use infinity_storage::timing::startup_complete;
use std::sync::Mutex;
use std::time::Duration;
use crate::db::{Db, Transaction};
use infinity_storage::{Executor, Error};
use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod};
use std::{io, sync::{Arc, atomic::AtomicI64}};
use tokio_postgres::NoTls;
use tracing::instrument::WithSubscriber;

/// In-memory log sink for the scoped subscriber, as in the services audit tests.
#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl io::Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> { self.0.lock().unwrap().extend_from_slice(bytes); Ok(bytes.len()) }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

#[tokio::test]
#[ignore = "requires an initialized dedicated PostgreSQL database; run this exact test in its own process"]
async fn database_timings_cover_pool_statements_and_transactions() {
    crate::tests::init_config();
    // Schema initialization has its own timings; this scenario measures only the calls below.
    let manager = Manager::from_config(crate::tests::database::database_config().to_pg_config().unwrap(), NoTls, ManagerConfig { recycling_method: RecyclingMethod::Verified });
    let db = Db { pool: Pool::builder(manager).max_size(1).runtime(deadpool_postgres::Runtime::Tokio1).build().unwrap(), online: Arc::new(AtomicI64::new(0)), progress_registry: Arc::new(crate::progress::Registry::default()), loss_tolerant_async_commit: true, #[cfg(all(test, any(feature = "tests-storage", feature = "tests-ships")))] commit_result: None };
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let capture = Capture(bytes.clone());
    let subscriber = tracing_subscriber::fmt().without_time().with_ansi(false).with_writer(move || capture.clone()).finish();
    let site = async move {
        startup_complete();
        // The warning names this external site: `query_one` sits at column 12
        // in the query call that follows the `site` binding.
        let site = (file!(), line!() + 1, 12);
        db.query_one("SELECT pg_sleep(0.11)", &[]).await.unwrap();
        Executor::query(&db, "SELECT 1", &[]).await.unwrap();
        db.uncached().query_one("SELECT 1", &[]).await.unwrap();
        db.transaction::<_, _, Error, (), _, _, _>(|tx, _| Box::pin(async move {
            tx.query_one("SELECT pg_sleep(1.1)", &[]).await.unwrap();
            Ok::<(), Error>(())
        }), |(), ()| async move { Ok(()) }).await.unwrap();
        // A transaction begun outside Db records nothing on explicit rollback.
        let mut client = db.pool.get().await.unwrap();
        Transaction::from(client.transaction().await.unwrap()).rollback().await.unwrap();
        drop(client);
        // Advance the shared timing window only after real database I/O finishes.
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(60)).await;
        tokio::time::resume();
        db.execute("SELECT 1", &[]).await.unwrap();
        site
    }.with_subscriber(subscriber).await;
    let output = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
    let (file, line, column) = site;
    let warns = |kind: &str| output.lines().filter(move |text| text.contains("database operation slow") && text.contains(&format!("kind=\"{kind}\""))).collect::<Vec<_>>();
    let location = format!("file=\"{file}\" line={line} column={column}");
    assert!(warns("statement").iter().any(|text| text.contains(&location)), "{output}");
    assert_eq!(warns("transaction").len(), 1, "{output}");
    assert!(output.lines().filter(|text| text.contains("database operation slow")).all(|text| text.contains("WARN")), "{output}");
    let summary: Vec<_> = output.lines().filter(|text| text.contains("database timing summary")).collect();
    assert_eq!(summary.len(), 1, "{output}");
    let counts = ["checkout", "statement", "transaction", "commit"].map(|kind| {
        let marker = format!("{kind}={{count=");
        summary[0].split_once(&marker).unwrap().1.split(',').next().unwrap().parse::<u64>().unwrap()
    });
    assert_eq!(counts, [4, 4, 1, 1]);
    for expected in ["checkout={count=4", "statement={count=4", "transaction={count=1", "commit={count=1", "top_complete=true", "overflow={count=0", concat!(file!(), ":")] {
        assert!(summary[0].contains(expected), "{expected}: {output}");
    }
}

