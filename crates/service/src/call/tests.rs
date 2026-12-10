use super::*;

#[test]
fn arg_int_maps_bool_nonint_missing_and_signed() {
    let args = [Value::Bool(true), Value::unicode("x"), Value::Int(-7)];
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service: "calendarMgr", method: "DeleteEvent", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
    assert_eq!((arg_int(&call, 0), arg_int(&call, 1), arg_int(&call, 3), arg_int(&call, 2)), (1, 0, 0, -7));
}

use infinity_storage::{Error, transaction::TransactionError};

#[test]
fn stale_snapshot_retries_through_internal_causes_only() {
    let typed: CallError = anyhow::Error::new(Error::StaleSnapshot("pre-lock snapshot changed")).context("loss capture").into();
    assert!(typed.is_retryable_transaction());
    let unrelated: CallError = anyhow::Error::new(Error::InvalidItemLockRequest("closure not locked")).context("loss capture").into();
    assert!(!unrelated.is_retryable_transaction());
    let stale_text: CallError = anyhow::anyhow!("stale operation snapshot: plain text").into();
    assert!(!stale_text.is_retryable_transaction());
}

#[test]
fn user_and_non_sql_internal_errors_do_not_retry() {
    let user = CallError::User { msg: "refused".into(), dict: Vec::new() };
    let internal = CallError::Internal(anyhow::anyhow!("unrelated failure").context("wrapped"));
    assert!(!user.is_retryable_transaction());
    assert!(!internal.is_retryable_transaction());
}
