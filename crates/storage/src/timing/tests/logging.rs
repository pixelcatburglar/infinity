//! Startup-boundary logging against the canonical timing state.
use super::super::*;
use std::{io, sync::Arc};
use tracing::instrument::WithSubscriber;

/// In-memory log sink for the scoped subscriber, as in the services audit tests.
#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl io::Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> { self.0.lock().unwrap().extend_from_slice(bytes); Ok(bytes.len()) }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

/// A slow operation logged before `startup_complete` is INFO with
/// `phase = "startup"`; afterwards the same message is WARN again.
#[tokio::test]
async fn slow_warning_switches_level_at_startup_boundary() {
    let previous = STARTUP_COMPLETE.swap(false, Ordering::Relaxed);
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let capture = Capture(bytes.clone());
    let subscriber = tracing_subscriber::fmt().without_time().with_ansi(false).with_writer(move || capture.clone()).finish();
    async move {
        Warn { kind: Kind::Statement, caller: Location::caller(), elapsed: Duration::from_secs(1), overflow: false }.log();
        startup_complete();
        Warn { kind: Kind::Statement, caller: Location::caller(), elapsed: Duration::from_secs(1), overflow: false }.log();
    }.with_subscriber(subscriber).await;
    STARTUP_COMPLETE.store(previous, Ordering::Relaxed);
    let output = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
    let slow: Vec<_> = output.lines().filter(|text| text.contains("database operation slow")).collect();
    assert_eq!(slow.len(), 2, "{output}");
    assert!(slow[0].contains("INFO") && slow[0].contains("phase=\"startup\""), "{output}");
    assert!(slow[1].contains("WARN") && !slow[1].contains("phase"), "{output}");
}