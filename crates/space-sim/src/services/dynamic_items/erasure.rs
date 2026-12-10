//! Same-identity erasure for `mutator_clear_dialog.py`. Restores the source type,
//! consumes one clearing item and removes only dynamic-owned bases/provenance.
//! Independent condition and soul binding survive; fitted/deployed targets refuse.
use std::collections::BTreeMap;
use infinity_core::{consts::{IX_TYPE_ID, MUTATOR_CLEAR_TYPE_ID}, messages::dynamic_items as msg};
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_storage::{dao::{dynamic_items, items::{dogma, loading::Item}}, Executor};
use infinity_sde::Sde;
use marshal::Value;
use crate::db::outbox::Outbox;
use super::{effective, mutation::Context, shared};

pub(super) async fn erase(ex: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut Outbox, context: &Context, target_id: i64, eraser_id: i64, expected: &[Item]) -> Result<(), CallError> {
    if target_id == eraser_id { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    let inputs = shared::lock_inputs(ex, sde, context, expected).await?;
    let target = inputs.iter().find(|item| item.item_id == target_id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
    let eraser = inputs.iter().find(|item| item.item_id == eraser_id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
    let metadata = dynamic_items::get(ex, target_id).await.map_err(db_err)?.ok_or_else(|| notify_error(msg::NOT_FOUND))?;
    if target.type_id != metadata.result_type_id || !target.singleton || target.quantity != 1 || eraser.type_id != MUTATOR_CLEAR_TYPE_ID || eraser.quantity < 1 || sde.types.get(MUTATOR_CLEAR_TYPE_ID).is_none() { return Err(notify_error(msg::INVALID_ITEMS)); }
    let owner = infinity_service::soul_bound::inheritance(ex, &[target_id, eraser_id], context.character).await?;
    let owned = effective::owned_attributes(sde, &metadata);
    dogma::clear_dynamic_overrides(ex, target_id, &owned).await.map_err(db_err)?;
    if !dynamic_items::restore_source_type(ex, target_id, metadata.result_type_id, metadata.source_type_id).await.map_err(db_err)? || !dynamic_items::remove(ex, target_id).await.map_err(db_err)? { return Err(notify_error(msg::CHANGED)); }
    shared::consume(ex, sde, outbox, &inputs, &BTreeMap::from([(eraser_id, 1)])).await?;
    shared::bind(ex, outbox, target_id, owner).await?;
    infinity_service::items::notify_item_change(ex, sde, outbox, target_id, vec![(IX_TYPE_ID, Value::Int(i64::from(metadata.result_type_id)))]).await?;
    shared::damaged(outbox, context.character, &[target_id]);
    Ok(())
}
