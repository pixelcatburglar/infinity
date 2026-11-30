//! Persist durable character notifications and enqueue their original client scatter event.
//! Uses game.notifications; delivery remains caller-owned and happens after commit.
use crate::{call::{db_err, CallError}, outbox::Notifications};
use infinity_core::time::filetime_now;
use infinity_storage::Executor;
use marshal::Value;

/// Post a notification to a character (and show it at once if they're online). `data` is
/// the YAML mapping the client's formatter for `type_id` reads; `group` is its
/// notificationconst group.
pub async fn post(db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), receiver: i64, type_id: i32, group: i32, sender: i64, data: &str) -> Result<(), CallError> {
    let created = filetime_now();
    let id = infinity_storage::dao::mail::insert_notification(db, receiver, type_id, group, sender, created, data).await.map_err(db_err)?;
    outbox.notify_pilot(receiver, "OnNotificationReceived", vec![Value::Int(id), Value::Int(type_id as i64), Value::Int(sender), Value::Int(created), Value::str(data)]);
    Ok(())
}

/// One `OnModuleAttributeChanges` entry.
pub fn attribute_change(owner: i64, item: Value, attribute: i32, new: Value, old: Value) -> Value {
    attribute_change_at(owner, item, attribute, new, old, filetime_now())
}

/// Build a dogma attribute change with an already captured FILETIME timestamp.
pub fn attribute_change_at(owner: i64, item: Value, attribute: i32, new: Value, old: Value, time: i64) -> Value {
    Value::tuple([
        Value::str("OnModuleAttributeChange"),
        Value::Int(owner),
        item,
        Value::Int(attribute as i64),
        Value::Int(time),
        new,
        old,
        Value::None,
    ])
}

#[cfg(test)] mod tests;
