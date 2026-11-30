//! PostgreSQL transaction-attempt identity for ambiguous business outcomes.
//! The only source is PostgreSQL's own transaction metadata: the current
//! transaction id and the committed/aborted status of a retained id. Nothing
//! here writes a table, opens a transaction, allocates a job or records an
//! operation history. Callers retain the opaque identifier themselves.

use crate::Executor;
use crate::Error;

/// Observed status of one retained transaction attempt. NULL, in progress and
/// an old or unavailable identifier are Unknown; none of them is a rollback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptStatus {
    Committed,
    Aborted,
    Unknown,
}

/// Read `pg_xact_status` of one retained full-width identifier. An empty or
/// non-decimal input returns Unknown without issuing a statement. A valid
/// decimal performs one SELECT: `committed` is Committed, `aborted` is
/// Aborted, and `in progress`, NULL or any other text is Unknown. A database
/// error, including one the query raises for an unavailable identifier, is
/// returned rather than guessed.
pub async fn status_in(ex: &(impl Executor + ?Sized), xid: &str) -> Result<AttemptStatus, Error> {
    if xid.is_empty() || !xid.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(AttemptStatus::Unknown);
    }
    let status: Option<String> = ex.query_one("SELECT pg_xact_status($1::text::xid8)::text AS status", &[&xid]).await?.get("status");
    Ok(match status.as_deref() {
        Some("committed") => AttemptStatus::Committed,
        Some("aborted") => AttemptStatus::Aborted,
        Some("in progress") | None => AttemptStatus::Unknown,
        Some(_) => AttemptStatus::Unknown,
    })
}

/// Read this transaction's native id as full-width decimal text (`xid8`).
/// Callers must invoke this inside the same explicit business transaction,
/// before the first write, and retain the returned string until the original
/// attempt is resolved or disposed of. `Db` autocommit captures a throwaway
/// transaction and is never a valid witness.
pub async fn current_in(ex: &(impl Executor + ?Sized)) -> Result<String, Error> {
    let xid: String = ex.query_one("SELECT pg_current_xact_id()::text AS attempt_id", &[]).await?.get("attempt_id");
    Ok(xid)
}
