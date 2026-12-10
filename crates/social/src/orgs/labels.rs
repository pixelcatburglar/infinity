//! Shared personal, corporation and alliance contact label definitions in game.org_labels.
//! Mirrors addressbookService.py and evemail.py; callers serialize on the owner row.
//! Mask destinations and authorization belong to each contact service; no synthetic events.
use super::{Owner, contacts};
use infinity_storage::{Executor, dao::orgs};
use infinity_service::{call::{db_err, notify_error, user_error, CallResult}, values::keyval, outbox::Notifications};
use infinity_core::messages;
use marshal::Value;
/// Client maxLong supports positive signed-i64 label bits through position 62.
const LABEL_BIT_END: u32 = 63;
/// appConst.mailMaxLabelSize, as enforced by evemail.ManageLabelsBase.CreateLabel.
const MAX_NAME_UNITS: usize = 40;
/// mailSvc.swatchColors contains IDs 0 through 17; None means no selected color.
const LAST_COLOR: i32 = 17;
pub async fn read(ex: &(impl Executor + ?Sized), owner: i64) -> CallResult {
    Ok(Value::Dict(orgs::labels(ex, owner).await.map_err(db_err)?.into_iter().map(|r| (Value::Int(r.id), keyval([("labelID", Value::Int(r.id)), ("name", Value::unicode(r.name)), ("color", r.color.map(|c| Value::Int(i64::from(c))).unwrap_or(Value::None))]))).collect()))
}
fn valid_name(name: &str) -> Result<(), infinity_service::call::CallError> {
    if name.trim().is_empty() { return Err(user_error(messages::MSG_MAIL_LABEL_MUST_PROVIDE_NAME, vec![])); }
    if name.encode_utf16().count() > MAX_NAME_UNITS {
        return Err(notify_error(messages::contacts::LABEL_NAME_TOO_LONG));
    }
    Ok(())
}
fn valid_color(color: Option<i32>) -> Result<(), infinity_service::call::CallError> {
    if color.is_some_and(|color| !(0..=LAST_COLOR).contains(&color)) {
        return Err(notify_error(messages::contacts::INVALID_LABEL));
    }
    Ok(())
}
pub async fn create(ex: &(impl Executor + ?Sized), owner: i64, name: &str, color: Option<i32>) -> CallResult {
    let name = name.trim();
    valid_name(name)?;
    valid_color(color)?;
    let used = orgs::labels(ex, owner).await.map_err(db_err)?;
    // evemail.CreateLabel rejects case-insensitive names after stripping whitespace.
    let key = name.to_lowercase();
    if used.iter().any(|label| label.name.to_lowercase() == key) {
        return Err(notify_error(messages::contacts::LABEL_NAME_EXISTS));
    }
    let id = (0..LABEL_BIT_END).map(|b| 1i64 << b).find(|bit| !used.iter().any(|label| label.id == *bit))
        .ok_or_else(|| notify_error(messages::LABEL_LIMIT_REACHED))?;
    orgs::insert_label(ex, owner, id, name, color).await.map_err(db_err)?;
    Ok(Value::Int(id))
}
pub async fn edit(ex: &(impl Executor + ?Sized), owner: i64, id: i64, name: Option<String>, color: Option<i32>) -> CallResult {
    valid_color(color)?;
    if name.is_none() && color.is_none() {
        return Err(user_error(messages::MSG_MAIL_LABEL_MUST_PROVIDE_NAME, vec![]));
    }
    let name = name.map(|name| name.trim().to_owned());
    if let Some(name) = &name {
        valid_name(name)?;
        // addressbook.CheckLabelName compares stripped names exactly when renaming.
        if orgs::labels(ex, owner).await.map_err(db_err)?.iter().any(|label| label.id != id && label.name == *name) {
            return Err(notify_error(messages::contacts::LABEL_NAME_EXISTS));
        }
    }
    if orgs::edit_label(ex, id, owner, name, color).await.map_err(db_err)? != 1 { return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)); }
    Ok(Value::None)
}
pub async fn delete(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner: Owner, id: i64) -> CallResult {
    if id <= 0 || !orgs::label_ids(ex, owner.id()).await.map_err(db_err)?.contains(&id) { return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)); }
    orgs::delete_label(ex, id, owner.id()).await.map_err(db_err)?;
    orgs::clear_label(ex, owner.id(), id).await.map_err(db_err)?;
    contacts::notify_masks(ex, outbox, owner, None).await?;
    Ok(Value::None)
}
/// Check a nonempty mask against definitions belonging to this owner only.
pub(crate) async fn validate_mask(ex: &(impl Executor + ?Sized), owner: i64, mask: i64) -> Result<(), infinity_service::call::CallError> {
    let available = orgs::label_ids(ex, owner).await.map_err(db_err)?.into_iter().fold(0, |mask, id| mask | id);
    if mask <= 0 || mask & !available != 0 { return Err(notify_error(messages::contacts::INVALID_LABEL)); }
    Ok(())
}
pub async fn change(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner: Owner, ids: &[i64], mask: i64, assign: bool) -> CallResult {
    validate_mask(ex, owner.id(), mask).await?;
    orgs::change_labels(ex, owner.id(), ids, mask, if assign { orgs::LabelChange::Assign } else { orgs::LabelChange::Remove }).await.map_err(db_err)?;
    contacts::notify_masks(ex, outbox, owner, Some(ids)).await?;
    Ok(Value::None)
}
