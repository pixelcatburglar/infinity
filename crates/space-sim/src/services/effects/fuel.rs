//! Effective module fuel requirements and actor-owned whole-bank payment.
//! Mirrors inventoryFlagsCommon.py hold priority; game.items is seeded on
//! entry and settled by the shared checkpoint/manual transaction authority.
//! Recurring consumption performs no SQL, Lua or cold fitting load.
use infinity_core::{consts::dogma::{ATTR_CONSUMPTION_QUANTITY, ATTR_CONSUMPTION_TYPE}, messages};
use crate::services::{combat::Ctx, inventory::fuel};
use infinity_service::call::{notify_error, CallError};
use infinity_dogma::Key;
use super::lifecycle::Module;

pub(super) fn refusal() -> CallError { notify_error(messages::effects::INSUFFICIENT_FUEL) }

/// Aggregate every module's positive requirement by type into the reused
/// buffer; per-module fractions round up before summing.
pub(super) fn requirements(fit: &infinity_dogma::Evaluator, modules: &[Module], mut requirements: Vec<(i32, i64)>) -> Result<Vec<(i32, i64)>, CallError> {
    requirements.clear();
    for module in modules {
        let key = Key::Module(module.id);
        if let Some((type_id, units)) = fuel::requirement(fit.value(key, ATTR_CONSUMPTION_TYPE), fit.value(key, ATTR_CONSUMPTION_QUANTITY))? {
            if fit.sde().types.get(type_id).is_none() { return Err(CallError::Internal(anyhow::anyhow!("unknown module fuel type {type_id}"))); }
            match requirements.iter_mut().find(|(id, _)| *id == type_id) {
                Some((_, total)) => *total = total.checked_add(units).ok_or_else(|| CallError::Internal(anyhow::anyhow!("module fuel total overflow")))?,
                None => requirements.push((type_id, units)),
            }
        }
    }
    requirements.sort_by_key(|(type_id, _)| *type_id);
    Ok(requirements)
}

pub(super) async fn consume_cycle(cx: &Ctx, requirements: Vec<(i32, i64)>, membership: Option<u64>) -> Result<Vec<(i32, i64)>, CallError> {
    if requirements.is_empty() { return Ok(requirements); }
    let (ship, owner) = (cx.ship_id, cx.char_id);
    let notify = cx.notify.clone();
    let (requirements, changes) = cx.world.with(cx.system_id, move |s| {
        let changes = s.consume_cargo(ship, owner, membership, &requirements, &notify);
        (requirements, changes)
    }).await.ok_or_else(refusal)?;
    changes?;
    // The actor sends each accepted change through this Ctx's captured sender.
    Ok(requirements)
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
