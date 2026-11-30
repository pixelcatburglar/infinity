//! Shared module-fuel availability planning and guarded spending.
//!
//! The effect adapter collects requirements from the resident fit; its actor
//! uses this pure hold-order planner without SQL. Guarded spending remains for
//! one-off tactical recloner settlement, which draws from a compiled explicit
//! hold order. Default callers keep the client bay order from
//! `inventoryFlagsCommon.py` `GetBaysToCheck`; the recloner passes its compiled
//! explicit flag order. A plan that cannot be met returns the typed
//! [`FuelShortage`]; stale-stack or database faults stay [`CallError`] at the
//! caller's transaction boundary. Quantities live in `game.items`.
use std::collections::BTreeMap;
use marshal::Value;
use infinity_core::consts::{FLAG_CARGO, FLAG_COLONY_RESOURCES_HOLD, FLAG_SPECIALIZED_FUEL_BAY, GROUP_FUEL_BLOCK, GROUP_ICE_PRODUCT, IX_STACK_SIZE};
use infinity_storage::dao::items::{loading::Item, quantities::{self, QuantityChange}};
use {infinity_storage::Executor, crate::db::outbox::Outbox};
use infinity_service::call::{db_err, CallError}; use infinity_service::items::{notify_item_change, notify_item_removed};

/// Which holds one fuel plan may draw from, and in what order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoldOrder<'a> {
    /// The client's per-type bay order from `inventoryFlagsCommon.py` `GetBaysToCheck`.
    ClientDefault,
    /// One explicit flag order applied to every fuel type.
    Explicit(&'a [i32]),
}

/// The plan cannot be met from the available, unreserved stacks in the allowed holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FuelShortage;

/// Each positive per-module requirement rounds up to indivisible units before aggregation.
pub(crate) fn requirement(type_value: f64, quantity: f64) -> Result<Option<(i32, i64)>, CallError> {
    if !type_value.is_finite() || !quantity.is_finite() || quantity < 0.0 || type_value < 0.0 || type_value.fract() != 0.0 || type_value > f64::from(i32::MAX) {
        return Err(CallError::Internal(anyhow::anyhow!("invalid module fuel attributes")));
    }
    if quantity == 0.0 { return Ok(None); }
    if type_value == 0.0 { return Err(CallError::Internal(anyhow::anyhow!("fuel quantity without type"))); }
    let units = quantity.ceil();
    if units >= i64::MAX as f64 { return Err(CallError::Internal(anyhow::anyhow!("module fuel quantity overflow"))); }
    Ok(Some((type_value as i32, units as i64)))
}

/// The client's bay order for one fuel type by its SDE group.
fn default_holds(group: Option<i32>) -> &'static [i32] {
    // The duplicate FuelBlock key in inventoryFlagsCommon.py:458-483 uses its last value.
    match group {
        Some(GROUP_ICE_PRODUCT) => &[FLAG_SPECIALIZED_FUEL_BAY, FLAG_CARGO],
        Some(GROUP_FUEL_BLOCK) => &[FLAG_COLONY_RESOURCES_HOLD, FLAG_CARGO],
        _ => &[FLAG_CARGO],
    }
}

fn holds<'a>(group: Option<i32>, order: HoldOrder<'a>) -> &'a [i32] {
    match order {
        HoldOrder::ClientDefault => default_holds(group),
        HoldOrder::Explicit(flags) => flags,
    }
}

/// Build the complete stack-change plan for every requirement, consuming the
/// allowed holds in `order`. A shortage of any type returns `Err` and discards
/// the unspent plan, so a call site never partially spends a failed candidate.
pub(crate) fn plan(requirements: &[(i32, i64)], items: &[Item], reserved: &[i64], sde: &infinity_sde::Sde, owner: i64, order: HoldOrder<'_>) -> Result<BTreeMap<i64, QuantityChange>, FuelShortage> {
    let mut changes = BTreeMap::new();
    plan_into(requirements, items, reserved, sde, owner, order, |index, change| {
        changes.insert(items[index].item_id, change);
    })?;
    Ok(changes)
}

/// Emit a complete stack-change plan without changing any stack. Only a
/// successful complete plan may be applied; a shortage leaves output unspent.
pub(crate) fn plan_into(requirements: &[(i32, i64)], items: &[Item], reserved: &[i64], sde: &infinity_sde::Sde, owner: i64, order: HoldOrder<'_>, mut emit: impl FnMut(usize, QuantityChange)) -> Result<(), FuelShortage> {
    for &(type_id, mut remaining) in requirements {
        let group = sde.types.get(type_id).and_then(|ty| ty.group_id);
        for &flag in holds(group, order) {
            for (index, item) in items.iter().enumerate().filter(|(_, item)| item.type_id == type_id && item.flag_id == flag && item.owner_id == owner && !item.singleton && item.quantity > 0 && reserved.binary_search(&item.item_id).is_err()) {
                let take = remaining.min(item.quantity);
                let left = item.quantity - take;
                emit(index, QuantityChange::new(item, (left > 0).then_some(left)));
                remaining -= take;
                if remaining == 0 { break; }
            }
            if remaining == 0 { break; }
        }
        if remaining != 0 { return Err(FuelShortage); }
    }
    Ok(())
}

/// Apply the planned stack changes and publish each touched stack; `short` is
/// the caller's refusal when a stack no longer matches the plan.
pub(crate) async fn spend<X: Send>(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, outbox: &mut Outbox<X>, items: &[Item], changes: &BTreeMap<i64, QuantityChange>, short: impl FnOnce() -> CallError) -> Result<(), CallError> {
    if !quantities::apply(ex, changes).await.map_err(db_err)? { return Err(short()); }
    for item in items {
        if let Some(change) = changes.get(&item.item_id) {
            if change.quantity.is_none() { notify_item_removed(outbox, item.clone()); }
            else { notify_item_change(ex, sde, outbox, item.item_id, vec![(IX_STACK_SIZE, Value::Int(item.quantity))]).await?; }
        }
    }
    Ok(())
}


#[cfg(all(test, feature = "tests-effects"))]
mod tests;
