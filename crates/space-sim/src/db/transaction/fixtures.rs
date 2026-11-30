//! Nested transactions used by database fixtures; no additional connection or cache.
use super::CachedTransaction;
impl CachedTransaction<'_> {
    #[cfg(feature = "tests-space")]
    pub(crate) async fn transaction(&mut self) -> Result<CachedTransaction<'_>, tokio_postgres::Error> {
        Ok(self.0.transaction().await?.into())
    }
    #[cfg(feature = "tests-economy")]
    pub(crate) async fn savepoint(&mut self, name: &str) -> Result<CachedTransaction<'_>, tokio_postgres::Error> {
        Ok(self.0.savepoint(name).await?.into())
    }
}

#[cfg(all(test, any(feature = "tests-storage", feature = "tests-ships")))]
pub(crate) mod commit_result {
    use std::sync::{Arc, Mutex};
    use tokio::sync::mpsc;

    #[derive(Debug, PartialEq, Eq)]
    pub(crate) enum GateError { Busy, Closed, Deadline }

    enum Decision { Deliver, Lose }
    struct Slot { generation: u64, deadline: tokio::time::Instant, entered: mpsc::Sender<()>, decision: mpsc::Receiver<Decision>, applied: mpsc::Sender<Result<(), GateError>> }
    pub(crate) struct CommitResultFamily { generation: Mutex<u64>, pending: Mutex<Option<Slot>> }
    pub(crate) struct CommitResultControl { family: Arc<CommitResultFamily> }
    pub(crate) struct CommitResultGate { generation: u64, deadline: tokio::time::Instant, entered: mpsc::Receiver<()>, decision: Option<mpsc::Sender<Decision>>, applied: mpsc::Receiver<Result<(), GateError>>, claimed: bool, family: Arc<CommitResultFamily> }

    impl CommitResultFamily { pub(crate) fn new() -> Arc<Self> { Arc::new(Self { generation: Mutex::new(0), pending: Mutex::new(None) }) } }
    impl CommitResultControl {
        pub(crate) fn new(family: Arc<CommitResultFamily>) -> Self { Self { family } }
        pub(crate) fn arm_next_commit(&self, deadline: tokio::time::Instant) -> Result<CommitResultGate, GateError> {
            let mut pending = self.family.pending.lock().map_err(|_| GateError::Closed)?;
            if pending.is_some() { return Err(GateError::Busy); }
            let mut generation = self.family.generation.lock().map_err(|_| GateError::Closed)?;
            *generation = generation.checked_add(1).ok_or(GateError::Closed)?;
            let armed = *generation;
            drop(generation);
            let (entered_tx, entered_rx) = mpsc::channel(1);
            let (decision_tx, decision_rx) = mpsc::channel(1);
            let (applied_tx, applied_rx) = mpsc::channel(1);
            *pending = Some(Slot { generation: armed, deadline, entered: entered_tx, decision: decision_rx, applied: applied_tx });
            drop(pending);
            Ok(CommitResultGate { generation: armed, deadline, entered: entered_rx, decision: Some(decision_tx), applied: applied_rx, claimed: false, family: Arc::clone(&self.family) })
        }
    }

    impl CommitResultGate {
        pub(crate) async fn committed(&mut self) -> Result<(), GateError> {
            tokio::time::timeout_at(self.deadline, self.entered.recv()).await.map_err(|_| GateError::Deadline)?.map(|_| ()).ok_or(GateError::Closed)
        }
        pub(crate) async fn deliver(mut self) -> Result<(), GateError> { self.finish(Decision::Deliver).await }
        pub(crate) async fn lose_result(mut self) -> Result<(), GateError> { self.finish(Decision::Lose).await }
        async fn finish(&mut self, decision: Decision) -> Result<(), GateError> {
            self.claimed = true;
            self.decision.as_ref().ok_or(GateError::Closed)?.send(decision).await.map_err(|_| GateError::Closed)?;
            tokio::time::timeout_at(self.deadline, self.applied.recv()).await.map_err(|_| GateError::Deadline)?.ok_or(GateError::Closed)?
        }
    }

    impl Drop for CommitResultGate {
        fn drop(&mut self) {
            if self.claimed { drop(self.decision.take()); return; }
            let Ok(mut pending) = self.family.pending.lock() else { return };
            if pending.as_ref().is_some_and(|slot| slot.generation == self.generation) { *pending = None; }
        }
    }

    pub(crate) async fn take_committed_result(db: &crate::db::Db) -> Result<(), infinity_storage::Error> {
        let Some(family) = &db.commit_result else { return Ok(()) };
        let mut slot = { let Ok(mut pending) = family.pending.lock() else { return Ok(()) }; let Some(slot) = pending.take() else { return Ok(()) }; slot };
        if tokio::time::Instant::now() >= slot.deadline { let _ = slot.applied.send(Err(GateError::Deadline)).await; return Ok(()); }
        let _ = slot.entered.send(()).await;
        let decision = tokio::time::timeout_at(slot.deadline, slot.decision.recv()).await;
        match decision {
            Ok(Some(Decision::Deliver)) => { let _ = slot.applied.send(Ok(())).await; Ok(()) }
            Ok(Some(Decision::Lose)) => { let _ = slot.applied.send(Ok(())).await; Err(infinity_storage::Error::CommitResultLost) }
            Ok(None) | Err(_) => { let _ = slot.applied.send(Err(GateError::Deadline)).await; Ok(()) }
        }
    }
}

#[cfg(all(test, any(feature = "tests-storage", feature = "tests-ships")))]
impl crate::db::Db {
    pub(crate) fn with_commit_result_control(&self) -> (Self, commit_result::CommitResultControl) {
        let family = commit_result::CommitResultFamily::new();
        let mut controlled = self.clone();
        controlled.commit_result = Some(std::sync::Arc::clone(&family));
        (controlled, commit_result::CommitResultControl::new(family))
    }
}
