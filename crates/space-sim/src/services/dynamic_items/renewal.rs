//! Disabled mutation renewal for `mutator_reactive_window.py`. Uses the target's
//! persisted mutator provenance and exact personal-hangar material quantities.
//! Only the disabled flag changes: identity, raw factors and condition survive.
use std::collections::BTreeMap;
use infinity_core::{consts::FLAG_HANGAR, messages::dynamic_items as msg};
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_storage::{dao::{dynamic_items, items::{dogma, loading::Item}}, Executor};
use infinity_sde::Sde;
use crate::db::outbox::Outbox;
use super::{effective, mutation::Context, shared};

pub(super) async fn renew(ex: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut Outbox, context: &Context, target_id: i64, expected: &[Item], materials: &BTreeMap<i64, i64>) -> Result<(), CallError> {
    let station = context.station.ok_or_else(|| notify_error(msg::DOCKED_REQUIRED))?;
    let inputs = shared::lock_inputs(ex, sde, context, expected).await?;
    let target = inputs.iter().find(|item| item.item_id == target_id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
    let metadata = dynamic_items::get(ex, target_id).await.map_err(db_err)?.ok_or_else(|| notify_error(msg::NOT_FOUND))?;
    if target.type_id != metadata.result_type_id || !target.singleton || target.quantity != 1 { return Err(notify_error(msg::INVALID_ITEMS)); }
    if !metadata.mutation_disabled { return Err(notify_error(msg::ALREADY_ACTIVE)); }
    let mutation = sde.dynamic_items.get(metadata.mutator_type_id).ok_or_else(|| notify_error(msg::INVALID_DATA))?;
    let mut total = 0i64;
    for (&id, &quantity) in materials {
        let material = inputs.iter().find(|item| item.item_id == id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
        if id == target_id || quantity <= 0 || material.quantity < quantity || material.type_id != metadata.mutator_type_id || material.location_id != station || material.flag_id != FLAG_HANGAR { return Err(notify_error(msg::INVALID_ITEMS)); }
        total = total.checked_add(quantity).ok_or_else(|| notify_error(msg::INVALID_ARGUMENT))?;
    }
    if total != mutation.renew_quantity || total <= 0 { return Err(notify_error(msg::INVALID_ITEMS)); }
    let ids: Vec<_> = materials.keys().copied().chain(std::iter::once(target_id)).collect();
    let owner = infinity_service::soul_bound::inheritance(ex, &ids, context.character).await?;
    if !dynamic_items::set_disabled_if(ex, target_id, true, false).await.map_err(db_err)? { return Err(notify_error(msg::CHANGED)); }
    shared::consume(ex, sde, outbox, &inputs, materials).await?;
    let mut active = metadata;
    active.mutation_disabled = false;
    for (id, value) in effective::effective_attributes(sde, &active, |_| 0) {
        if !dogma::set_override(ex, target_id, id, value).await.map_err(db_err)? { return Err(notify_error(msg::CHANGED)); }
    }
    shared::bind(ex, outbox, target_id, owner).await?;
    shared::damaged(outbox, context.character, &[target_id]);
    Ok(())
}
