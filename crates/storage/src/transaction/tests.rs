//! Retry classification follows typed PostgreSQL conflicts and storage markers.
use super::*;

#[test]
fn stale_snapshot_is_retryable_while_other_markers_are_not() {
    assert!(Error::StaleSnapshot("pre-lock snapshot changed").is_retryable_transaction());
    assert!(!Error::InvalidItemLockRequest("closure not locked").is_retryable_transaction());
    assert!(!Error::Progress(anyhow::anyhow!("preparation failed")).is_retryable_transaction());
}

#[test]
fn only_deadlocks_and_serialization_failures_retry() {
    assert!(retryable_sqlstate(Some(&SqlState::T_R_DEADLOCK_DETECTED)));
    assert!(retryable_sqlstate(Some(&SqlState::T_R_SERIALIZATION_FAILURE)));
    assert!(!retryable_sqlstate(Some(&SqlState::UNIQUE_VIOLATION)));
    assert!(!retryable_sqlstate(None));
}
