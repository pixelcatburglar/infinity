//! Resident quantity debits for recurring module fuel in cargo, fuel and colony
//! resource holds (inventoryFlagsCommon.py). Durable items remain the existence
//! and ownership authority. Cold entry and committed manual operations seed only
//! these debit candidates; dirty quantities share the combat checkpoint gate.
//! No inventory ownership changes, SQL or asynchronous work run in actor turns.
use super::{CombatPhase, System};
use crate::space::World;
use infinity_service::inventory::CYCLE_CARGO_FLAGS;
use infinity_storage::{Executor, dao::items::{loading::{Item, ItemQuery}, quantities::{self, QuantityChange}}};
use infinity_service::call::{db_err, CallError};
use std::collections::BTreeMap;

pub(crate) fn refusal() -> CallError {
    infinity_service::call::notify_error(infinity_core::messages::effects::INSUFFICIENT_FUEL)
}
#[derive(Default)]
pub(crate) struct Resident {
    pub held: bool,
    pub refresh: bool,
    items: Vec<Item>,
    saved: BTreeMap<i64, i64>,
    reserved: Vec<i64>,
    plan: Vec<Option<QuantityChange>>,
}

/// Quantity authority for a condition transfer: a frozen actor capture, or
/// the prepared fit seeded after this transaction's cargo mutations.
pub(crate) enum TransferSource {
    Captured,
    Prepared,
}

#[derive(Clone, Debug)]
pub(crate) struct Debit {
    pub generation: u64,
    pub before: Item,
    pub remaining: i64,
}

pub(crate) async fn seed(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, ship: i64) -> Result<Resident, CallError> {
    let mut items = infinity_service::items::load_items(ex, sde, ItemQuery::LocationFlags(ship, &CYCLE_CARGO_FLAGS)).await.map_err(db_err)?;
    items.retain(|item| !item.singleton && item.quantity > 0);
    items.sort_unstable_by_key(|item| item.item_id);
    let ids: Vec<_> = items.iter().map(|item| item.item_id).collect();
    let reserved = infinity_storage::dao::items::reservations::reserved(ex, &ids).await.map_err(db_err)?;
    let saved = items.iter().map(|item| (item.item_id, item.quantity)).collect();
    let plan = vec![None; items.len()];
    Ok(Resident { held: false, refresh: false, items, saved, reserved, plan })
}

impl Resident {
    pub(crate) fn dirty(&self) -> bool {
        self.items.iter().any(|item| self.saved.get(&item.item_id) != Some(&item.quantity))
    }

    pub(crate) fn capture(&self, generation: u64) -> Vec<Debit> {
        self.items.iter().filter_map(|item| {
            let &quantity = self.saved.get(&item.item_id)?;
            (quantity != item.quantity).then(|| Debit { generation, before: Item { quantity, ..item.clone() }, remaining: item.quantity })
        }).collect()
    }

    pub(crate) fn project(&self, items: &mut Vec<Item>) {
        for item in items.iter_mut() {
            if let Ok(index) = self.items.binary_search_by_key(&item.item_id, |current| current.item_id) {
                let current = &self.items[index];
                item.quantity = current.quantity;
            }
        }
        items.retain(|item| item.singleton || item.quantity > 0);
    }

    /// Carry the complete effective quantity projection across a transfer whose
    /// prepared fit may have been loaded before the final freeze.
    pub(crate) fn carry(&self) -> Vec<Item> { self.items.clone() }
    pub(crate) fn restore(&mut self, items: Vec<Item>) {
        self.items = items.into_iter().filter(|item| item.quantity > 0).collect();
        self.items.sort_unstable_by_key(|item| item.item_id);
        self.saved = self.items.iter().map(|item| (item.item_id, item.quantity)).collect();
        self.plan.resize(self.items.len(), None);
    }
}

pub(crate) async fn settle(ex: &(impl Executor + ?Sized), debits: &[Debit]) -> Result<(), CallError> {
    let changes = debits.iter().map(|debit| (debit.before.item_id,
        QuantityChange::new(&debit.before, (debit.remaining > 0).then_some(debit.remaining)))).collect();
    if !quantities::save_debits(ex, &changes).await.map_err(db_err)? {
        return Err(refusal());
    }
    Ok(())
}

impl System {
    pub(crate) fn cargo_refreshes(&self) -> Vec<(i64, u64)> {
        self.actor_combat.iter().filter(|(_, record)| record.fit.cycle_cargo.refresh)
            .map(|(&ship, record)| (ship, record.membership_generation)).collect()
    }
    pub(crate) fn release_cargo_refresh(&mut self, ship: i64, membership: u64) {
        if let Some(record) = self.actor_combat.get_mut(&ship).filter(|record| record.membership_generation == membership) {
            record.fit.cycle_cargo.held = false;
            record.fit.cycle_cargo.refresh = false;
        }
    }
    pub(crate) fn capture_cargo(&self, ships: &[i64], held: bool) -> Vec<Debit> {
        self.actor_combat.iter().filter(|(ship, record)| (ships.is_empty() || ships.contains(ship)) && record.fit.cycle_cargo.held == held)
            .flat_map(|(_, record)| record.fit.cycle_cargo.capture(record.membership_generation)).collect()
    }

    pub(crate) fn acknowledge_cargo(&mut self, debits: &[Debit]) {
        for debit in debits {
            let Some(record) = self.actor_combat.get_mut(&debit.before.location_id) else { continue };
            if record.membership_generation != debit.generation { continue; }
            let cargo = &mut record.fit.cycle_cargo;
            if cargo.saved.get(&debit.before.item_id) == Some(&debit.before.quantity) {
                cargo.saved.insert(debit.before.item_id, debit.remaining);
            }
            cargo.items.retain(|item| item.quantity > 0 || cargo.saved.get(&item.item_id) != Some(&0));
        }
        self.refresh_loaded_counter();
    }

    pub(crate) fn consume_cargo(&mut self, ship: i64, owner: i64, membership: Option<u64>, requirements: &[(i32, i64)], notify: &crate::space::NotifyTx) -> Result<(), CallError> {
        if self.loaded_use_paused() || !self.ball(ship).is_some_and(|ball| ball.char_id == Some(owner)) {
            return Err(refusal());
        }
        let record = self.actor_combat.get_mut(&ship).ok_or_else(refusal)?;
        if membership != Some(record.membership_generation) { return Err(refusal()); }
        let cargo = &mut record.fit.cycle_cargo;
        if cargo.held || !matches!(record.phase, CombatPhase::Live) { return Err(refusal()); }
        cargo.plan.clear();
        cargo.plan.resize(cargo.items.len(), None);
        crate::services::inventory::fuel::plan_into(requirements, &cargo.items, &cargo.reserved,
            record.fit.dogma.sde(), owner, crate::services::inventory::fuel::HoldOrder::ClientDefault, |index, change| cargo.plan[index] = Some(change))
            .map_err(|_| refusal())?;
        for (item, change) in cargo.items.iter_mut().zip(&cargo.plan) {
            if let Some(change) = change {
                let before = item.quantity;
                item.quantity = change.quantity.unwrap_or(0);
                let (location, quantity, key, old) = if item.quantity == 0 {
                    (infinity_core::consts::LOCATION_JUNKYARD, before, infinity_core::consts::IX_LOCATION_ID, item.location_id)
                } else {
                    (item.location_id, item.quantity, infinity_core::consts::IX_STACK_SIZE, before)
                };
                let row = infinity_service::items::item_row_at(item, location, quantity);
                let delta = infinity_service::items::item_change_dict([(key, marshal::Value::Int(old))]);
                let _ = notify.send(("OnItemChange".to_string(), vec![row, delta, marshal::Value::None]));
            }
        }
        Ok(())
    }

    pub(crate) fn project_cargo(&self, ship: i64, items: &mut Vec<Item>) -> Result<(), CallError> {
        if let Some(record) = self.actor_combat.get(&ship) {
            if record.fit.cycle_cargo.held { return Err(refusal()); }
            record.fit.cycle_cargo.project(items);
        }
        Ok(())
    }
}

impl World {
    /// Called only with the ship quiesced and its existing snapshot gate held.
    /// A failed refresh keeps the hold: spending a stale manual view is unsafe.
    pub(crate) async fn refresh_cycle_cargo(&self, system: i64, ship: i64, membership: u64) -> Result<(), CallError> {
        let cargo = seed(&self.db, self.sde(), ship).await?;
        self.with(system, move |s| {
            if let Some(record) = s.actor_combat.get_mut(&ship).filter(|record| record.membership_generation == membership) {
                record.fit.cycle_cargo = Resident { held: true, ..cargo };
            }
        }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("system stopped refreshing cycle cargo")))
    }
}

/// Overlay actor-owned quantities on durable rows; never invent inventory.
pub(crate) async fn effective(world: &World, system: Option<i64>, mut items: Vec<Item>) -> Result<Vec<Item>, CallError> {
    let Some(system) = system else { return Ok(items) };
    world.with(system, move |s| {
        let mut ships: Vec<_> = items.iter().map(|item| item.location_id).collect();
        ships.sort_unstable();
        ships.dedup();
        for ship in ships { s.project_cargo(ship, &mut items)?; }
        Ok(items)
    }).await.ok_or_else(refusal)?
}

#[cfg(all(test, feature = "tests-space"))] mod tests;
