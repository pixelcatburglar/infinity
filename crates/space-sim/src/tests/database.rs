//! Dedicated test database initialization and real server row-layout validation.

use infinity_config::deployment;
use std::sync::OnceLock;
#[cfg(feature = "tests-runtime")]
use std::{sync::atomic::{AtomicBool, AtomicU64, Ordering}, time::Duration};

/// Dedicated test-database configuration shared by every domain: the test URL
/// with the downgrade guard off, so connects never refuse on recorded history.
pub(crate) fn database_config() -> deployment::DatabaseConfig {
    deployment::DatabaseConfig {
        url: std::env::var("INFINITY_TEST_DATABASE_URL").expect("INFINITY_TEST_DATABASE_URL must name a dedicated test database"),
        schema_downgrade_guard: false,
        ..Default::default()
    }
}

/// Runs `initialize` once per `state` on a joined scoped worker thread while
/// concurrent callers block for the published result. A stored failure,
/// including a worker panic, is permanent: every caller panics with the same
/// message instead of retrying.
fn initialize_once(state: &OnceLock<Result<(), String>>, initialize: impl FnOnce() -> Result<(), String> + Send) {
    let result = state.get_or_init(|| std::thread::scope(|scope| match std::thread::Builder::new().spawn_scoped(scope, initialize) {
        Ok(worker) => worker.join().unwrap_or_else(|payload| Err(panic_message(payload))),
        Err(error) => Err(format!("spawning initialization worker: {error:#}")),
    }));
    if let Err(error) = result { panic!("{error}"); }
}

/// Display text for a joined worker's panic payload; a payload without a
/// string message reports that fact instead of inventing a cause.
fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<String>() { message.clone() }
    else if let Some(message) = payload.downcast_ref::<&'static str>() { (*message).to_string() }
    else { "initialization worker panicked with a payload that carries no message".to_string() }
}

pub(crate) fn test_database() -> deployment::DatabaseConfig {
    crate::tests::init_config();
    let config = database_config();
    // A synchronous helper cannot block on the caller's Tokio runtime, so one
    // worker applies the schema on its own current-thread runtime once per
    // process; only success lets callers connect without replaying it.
    static INITIALIZED: OnceLock<Result<(), String>> = OnceLock::new();
    initialize_once(&INITIALIZED, || {
        let initial = deployment::DatabaseConfig { schema_on_start: true, ..config.clone() };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|error| format!("{error:#}"))?;
        runtime.block_on(async { crate::db::Db::connect(&initial).await.map(|_| ()).map_err(|error| format!("{error:#}")) })
    });
    deployment::DatabaseConfig { schema_on_start: false, ..config }
}

#[cfg(feature = "tests-runtime")]
#[test]
fn initialize_once_runs_work_once_and_callers_wait() {
    let state = OnceLock::new();
    let calls = AtomicU64::new(0);
    let completed = AtomicBool::new(false);
    std::thread::scope(|scope| for _ in 0..4 {
        scope.spawn(|| { initialize_once(&state, || { calls.fetch_add(1, Ordering::Relaxed); std::thread::sleep(Duration::from_millis(50)); completed.store(true, Ordering::Release); Ok(()) }); assert!(completed.load(Ordering::Acquire)); });
    });
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[cfg(feature = "tests-runtime")]
#[test]
fn initialize_once_caches_failure_and_panics_on_every_call() {
    let state = OnceLock::new();
    let calls = AtomicU64::new(0);
    let call = || initialize_once(&state, || { calls.fetch_add(1, Ordering::Relaxed); panic!("injected failure") });
    let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&call)).unwrap_err();
    let second = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&call)).unwrap_err();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    for payload in [first, second] {
        let message = payload.downcast::<String>().map(|text| *text).unwrap_or_default();
        assert!(message.contains("injected failure"), "{message}");
    }
}

#[cfg(feature = "tests-runtime")]
#[test]
fn mining_progress_batch_rows_respect_server_layout() {
    let progress_log_size = std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>();
    let mut config = infinity_config::Config::default();
    config.validate(progress_log_size).unwrap();
    config.mining.progress_batch_rows = (isize::MAX as usize / progress_log_size) as i64;
    config.validate(progress_log_size).unwrap();
    config.mining.progress_batch_rows += 1;
    assert!(config.validate(progress_log_size).unwrap_err().to_string().contains("mining.progress_batch_rows"));
}
