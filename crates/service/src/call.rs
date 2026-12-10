//! Remote-call inputs, refusals and transaction-aware errors. No transport state is retained.
use marshal::Value;
use infinity_core::messages;

/// Identity of one authenticated transport request, retained across nested bound calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct RequestKey {
    pub session_id: i64,
    pub call_id: i64,
}

pub struct Call<'a> {
    /// Absent for internal calls without an authenticated transport envelope.
    pub request: Option<RequestKey>,
    pub service: &'a str,
    pub method: &'a str,
    pub args: &'a [Value],
    pub kwargs: &'a Value,
    /// Call on a bound object (moniker) rather than a service.
    pub bound: bool,
    /// The moniker's bindParams for bound calls.
    pub bind_params: Option<&'a Value>,
}

#[derive(Debug)]
pub enum CallError {
    /// Shown to the player via `eveexceptions.UserError(msg, dict)`.
    User { msg: String, dict: Vec<(String, Value)> },
    Internal(anyhow::Error),
}

impl From<anyhow::Error> for CallError {
    fn from(e: anyhow::Error) -> Self {
        CallError::Internal(e)
    }
}

impl From<infinity_storage::Error> for CallError {
    fn from(error: infinity_storage::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl infinity_storage::transaction::TransactionError for CallError {
    fn is_retryable_transaction(&self) -> bool {
        use infinity_storage::transaction::{retryable_postgres, TransactionError};
        match self {
            Self::User { .. } => false,
            Self::Internal(error) => error.chain().any(|cause| {
                cause.downcast_ref::<infinity_storage::Error>().is_some_and(TransactionError::is_retryable_transaction)
                    || cause.downcast_ref::<tokio_postgres::Error>().is_some_and(retryable_postgres)
            }),
        }
    }
}

pub type CallResult = Result<Value, CallError>;

pub fn db_err(e: impl Into<anyhow::Error>) -> CallError {
    CallError::Internal(e.into())
}

/// Convert a startup or scheduled-operation refusal without wrapping internal errors.
pub fn startup_call_error(error: CallError) -> anyhow::Error {
    match error {
        CallError::Internal(error) => error,
        CallError::User { msg, .. } => anyhow::anyhow!(msg),
    }
}

/// Raise the client's named error with its substitution dictionary.
pub fn user_error(msg: &str, dict: Vec<(String, Value)>) -> CallError {
    CallError::User { msg: msg.into(), dict }
}

pub fn notify_error(text: impl Into<String>) -> CallError {
    user_error(messages::MSG_CUSTOM_NOTIFY, vec![("notify".into(), Value::unicode(text.into()))])
}

/// Read a call argument as text, trimming whitespace; missing or non-text arguments become empty.
pub fn trimmed_arg_text(call: &Call<'_>, index: usize) -> String {
    call.args.get(index).and_then(|v| v.as_text()).map(|t| t.trim().to_string()).unwrap_or_default()
}

/// Read client text, limiting it to `max` Unicode characters.
pub fn value_text(v: Option<&Value>, max: usize) -> String {
    v.and_then(|v| v.as_text()).map(|t| t.chars().take(max).collect()).unwrap_or_default()
}

/// Read integer IDs from a single integer or an iterable client value.
pub fn value_ids(v: Option<&Value>) -> Vec<i64> {
    match v {
        Some(Value::Int(i)) => vec![*i],
        Some(v) => v.items().map(|it| it.iter().filter_map(|x| x.as_int()).collect()).unwrap_or_default(),
        None => vec![],
    }
}

/// Read integer IDs from an iterable client value.
pub fn value_id_list(v: Option<&Value>) -> Vec<i64> {
    v.and_then(|v| v.items()).unwrap_or(&[]).iter().filter_map(|v| v.as_int()).collect()
}

pub fn value_int(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Int(id)) => Some(*id),
        _ => None,
    }
}

pub fn value_positive_id(value: Option<&Value>) -> Option<i64> {
    value_int(value).filter(|id| *id > 0)
}

pub fn arg_int(call: &Call<'_>, index: usize) -> i64 {
    call.args.get(index).and_then(Value::as_int).unwrap_or(0)
}

impl From<infinity_core::isk::AmountError> for CallError {
    fn from(_: infinity_core::isk::AmountError) -> Self { notify_error(messages::wallets::INVALID_AMOUNT) }
}

#[cfg(test)]
mod tests;
