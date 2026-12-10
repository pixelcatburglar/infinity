//! Shared instance-binding wire values and descendant ownership policy.
//! Mirrors soulBound client records and OnSoulBoundChanged; reads sparse game
//! bindings. Callers own custody, permanent type policy and postcommit dispatch.
use marshal::Value;
use infinity_storage::Executor;
use crate::{call::{CallError, db_err}, outbox::Notifications, values::keyval};

pub fn binding_value(item: i64, owner: i64, bound: bool) -> Value {
    keyval([("itemID", Value::Int(item)), ("bound", Value::Int(i64::from(bound))), ("ownerID", Value::Int(owner))])
}

pub fn notify_changed(outbox: &mut (impl Notifications + ?Sized), item: i64, owner: i64, bound: bool) {
    outbox.notify_pilot(owner, "OnSoulBoundChanged", vec![binding_value(item, owner, bound)]);
}

pub async fn transfer_allowed(ex: &(impl Executor + ?Sized), roots: &[i64], owner: i64) -> Result<bool, CallError> {
    infinity_storage::dao::items::soul_bound::transfer_allowed(ex, roots, owner).await.map_err(db_err)
}

/// Fold consumed inputs before deleting them; any bound input binds the output.
pub async fn inheritance(ex: &(impl Executor + ?Sized), ids: &[i64], owner: i64) -> Result<Option<i64>, CallError> {
    let bindings = infinity_storage::dao::items::soul_bound::bindings(ex, ids).await.map_err(db_err)?;
    if bindings.values().any(|bound| *bound != owner) {
        return Err(crate::call::notify_error(infinity_core::messages::soul_bound::TRANSFER_FORBIDDEN));
    }
    Ok((!bindings.is_empty()).then_some(owner))
}
