//! Guarded persisted item damage writes and their original dogma notification entry.
//! Uses game.item_attributes; callers own locking, authorization, pricing and dispatch.
use infinity_storage::{Executor, dao::items::dogma};
use marshal::Value;
use crate::{call::{db_err, CallError}, notifications::attribute_change};

/// Persist one armor or hull damage value on a locked singleton and build its
/// `OnModuleAttributeChanges` entry. `None` means the target row was lost; the
/// caller turns that into its own refusal. Other attributes, online state and
/// pricing are never written through this path.
pub async fn write_damage(
    ex: &(impl Executor + ?Sized), owner: i64, item: i64, attribute: i32, old: f64, new: f64,
) -> Result<Option<Value>, CallError> {
    Ok(dogma::set_override(ex, item, attribute, new).await.map_err(db_err)?
        .then(|| attribute_change(owner, Value::Int(item), attribute, Value::Float(new), Value::Float(old))))
}
