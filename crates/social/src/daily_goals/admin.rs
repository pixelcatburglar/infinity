//! Persisted QA authority and audited daily mutation.
//! Account roles, ownership and audit receipts remain authoritative; online-session
//! identity and Lua content admission are checked by the upper caller.
pub mod closure;
use infinity_core::consts::ROLE_QA;
use infinity_config::game::daily_goals::DailyGoalsConfig;
use infinity_storage::{Executor, transaction::TransactionError, dao::{accounts::authentication, characters::persistence, daily_goals::receipts::{self, AuditRow}}};
use super::{Error, progress::{ApplyError, Effects, prepare::PreparedChange}};

pub async fn authority(ex: &(impl Executor + ?Sized), user: i64, character: i64, config: &DailyGoalsConfig) -> Result<(), Error> {
    if user <= 0 || character <= 0 || !config.qa_account_ids.contains(&user)
        || !persistence::owned(ex, user, character).await?
        || !authentication::role(ex, user).await?.is_some_and(|role| role & ROLE_QA != 0) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

pub fn matches(row: &AuditRow, actor: i64, target: i64, goal: &str, payload: &serde_json::Value) -> Result<bool, Error> {
    let stored: serde_json::Value = serde_json::from_str(&row.payload).map_err(anyhow::Error::from)?;
    Ok(row.actor_id == actor && row.subject_id == target && row.goal_id == goal && row.operation == "progress" && &stored == payload)
}

#[derive(Debug)]
pub enum TxError { Stale, Domain(Error) }
impl From<infinity_storage::Error> for TxError { fn from(e: infinity_storage::Error) -> Self { Self::Domain(e.into()) } }
impl From<Error> for TxError { fn from(e: Error) -> Self { Self::Domain(e) } }
impl From<ApplyError> for TxError { fn from(e: ApplyError) -> Self { match e { ApplyError::Reprepare => Self::Stale, ApplyError::Domain(e) => Self::Domain(e) } } }
impl TransactionError for TxError { fn is_retryable_transaction(&self) -> bool { match self { Self::Domain(e) => e.is_retryable_transaction(), Self::Stale => false } } }

pub async fn apply<P>(tx: &(impl Executor + ?Sized), outbox: &mut impl Effects, user: i64, actor: i64, target: i64, goal: &str, payload: &serde_json::Value, config: &DailyGoalsConfig, audit: &AuditRow, prepared: &PreparedChange<P>) -> Result<(), TxError> {
    prepared.prelock(tx).await?;
    authority(tx, user, target, config).await?;
    if let Some(existing) = receipts::audit(tx, &audit.audit_id).await? {
        return if matches(&existing, actor, target, goal, payload)? { Ok(()) } else { Err(TxError::Domain(Error::Invalid)) };
    }
    if !receipts::insert_audit(tx, audit).await? {
        let existing = receipts::audit(tx, &audit.audit_id).await?;
        return match existing { Some(row) if matches(&row, actor, target, goal, payload)? => Ok(()), Some(_) => Err(TxError::Domain(Error::Invalid)), None => Err(TxError::Domain(Error::Unavailable)) };
    }
    prepared.apply(tx, outbox).await?;
    Ok(())
}

/// Recognize the exact original audit before preparing another mutation.
pub async fn replay(ex: &(impl Executor + ?Sized), uuid: &str, actor: i64, target: i64, goal: &str, payload: &serde_json::Value) -> Result<Option<()>, Error> {
    match receipts::audit(ex, uuid).await? {
        Some(existing) if matches(&existing, actor, target, goal, payload)? => Ok(Some(())),
        Some(_) => Err(Error::Invalid),
        None => Ok(None),
    }
}
