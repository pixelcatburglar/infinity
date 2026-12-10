//! Organization contact relationship mutations and real address-book notifications.
//! Mirrors addressbookService.OnOrganizationContactsUpdated against game.org_contacts.
//! No private character contacts or diplomacy standings aggregate is owned here.
use super::{Owner, audience};
use infinity_storage::{Executor, dao::orgs};
use infinity_service::{call::{db_err, notify_error, CallResult}, outbox::Notifications, values::keyval};
use infinity_core::messages;
use marshal::Value;
pub async fn read(ex: &(impl Executor + ?Sized), owner: i64) -> CallResult {
    Ok(Value::Dict(orgs::contacts(ex, owner).await.map_err(db_err)?.into_iter().map(|r| (Value::Int(r.id), keyval([("contactID", Value::Int(r.id)), ("relationshipID", Value::Float(r.relationship)), ("labelMask", Value::Int(r.label_mask))]))).collect()))
}
pub async fn notify(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner: Owner, updates: Vec<Value>) -> Result<(), infinity_service::call::CallError> {
    if updates.is_empty() { return Ok(()); }
    for pilot in audience(ex, owner).await? { outbox.notify_pilot(pilot, "OnOrganizationContactsUpdated", vec![Value::Int(owner.id()), Value::list(updates.clone())]); }
    Ok(())
}
fn validate(owner: Owner, ids: &[i64], relationship: f64) -> Result<(), infinity_service::call::CallError> {
    if !relationship.is_finite() || !(-10.0..=10.0).contains(&relationship) || ids.iter().any(|id| *id <= 0 || *id == owner.id()) { return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)); }
    Ok(())
}
pub async fn set(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner: Owner, ids: &[i64], relationship: f64) -> CallResult {
    validate(owner, ids, relationship)?;
    let mut ids = ids.to_vec(); ids.sort_unstable(); ids.dedup();
    for id in &ids { orgs::upsert_contact(ex, owner.id(), *id, relationship).await.map_err(db_err)?; }
    // An existing contact updates its relationship only when labelMask is None.
    notify(ex, outbox, owner, ids.into_iter().map(|id| Value::tuple([Value::Int(id), Value::Float(relationship), Value::None])).collect()).await?;
    Ok(Value::None)
}
pub async fn edit(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner: Owner, ids: &[i64], relationship: f64) -> CallResult {
    validate(owner, ids, relationship)?;
    orgs::update_relationship(ex, owner.id(), ids, relationship).await.map_err(db_err)?;
    let updates = orgs::contacts(ex, owner.id()).await.map_err(db_err)?.into_iter().filter(|r| ids.contains(&r.id))
        .map(|r| Value::tuple([Value::Int(r.id), Value::Float(r.relationship), Value::None])).collect();
    notify(ex, outbox, owner, updates).await?;
    Ok(Value::None)
}
pub async fn delete(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner: Owner, ids: &[i64]) -> CallResult {
    orgs::delete_contacts(ex, owner.id(), ids).await.map_err(db_err)?;
    notify(ex, outbox, owner, ids.iter().map(|id| Value::tuple([Value::Int(*id), Value::None, Value::None])).collect()).await?;
    Ok(Value::None)
}
pub(super) async fn notify_masks(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner: Owner, ids: Option<&[i64]>) -> Result<(), infinity_service::call::CallError> {
    let updates = orgs::contacts(ex, owner.id()).await.map_err(db_err)?.into_iter().filter(|r| ids.is_none_or(|ids| ids.contains(&r.id))).map(|r| Value::tuple([Value::Int(r.id), Value::Float(r.relationship), Value::Int(r.label_mask)])).collect();
    notify(ex, outbox, owner, updates).await
}
