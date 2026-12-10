//! Physical contents of one locked ship loss. The active descendant closure is
//! distinct from the larger lock union, which may contain external reservation
//! sources, medical rows and escaped ships. Loaded charges are read after the
//! actor's pending absolute quantities have been settled.
//! Dropped physical items retain binding identity; materialized loaded charges
//! retain the binding captured before the lost hull's charge rows are deleted.
//!
//! The client kill report represents these facts separately; this module does
//! not grant access, move custody or publish space state.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use infinity_core::consts::{CATEGORY_SHIP, FLAG_RIG_FIRST, FLAG_RIG_LAST, FLAG_SUBSYSTEM_FIRST, FLAG_SUBSYSTEM_LAST};
use {infinity_storage::{dao::items::{inventory, parent_locks::{LockedItems, Parent}, ship}, Executor}}; use infinity_service::call::{db_err, CallError};
use infinity_sde::Sde;

pub(super) struct Item {
    pub row: Parent,
    pub dropped: i64,
    pub destroyed: i64,
    pub recovered: bool,
}

pub(super) struct Charge {
    pub ship: i64,
    pub owner: i64,
    pub flag: i32,
    pub type_id: i32,
    pub binding_owner: Option<i64>,
    pub dropped: i64,
    pub destroyed: i64,
}

pub(in crate::services) struct Manifest {
    items: Vec<Item>,
    charges: Vec<Charge>,
}

/// Create the one persistent wreck, its frozen rights and its deadline job in
/// the caller's loss transaction. Capsules have no wreck.
pub(in crate::services) async fn create_debris(
    ex: &(impl Executor + ?Sized), sde: &Sde, ship: i64, ship_type: i32, owner: i64,
    system: i64, position: [f64; 3], now: i64, killmail_id: i64,
    rights: &infinity_storage::dao::items::loot_rights::LootRights, lifetime_seconds: i64,
) -> Result<Option<infinity_storage::dao::killmails::loss::DebrisOutcome>, CallError> {
    if super::medical::is_capsule(sde, ship_type) { return Ok(None); }
    let hull = sde.types.get(ship_type).ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss hull type missing")))?;
    let group = hull.group_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss hull group missing")))?;
    let wreck_type = sde.wrecks.get(ship_type, group, hull.race_id.unwrap_or(0))
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss wreck mapping missing")))?;
    let root = infinity_storage::dao::items::creation::positioned(ex, wreck_type, owner, system, position).await.map_err(db_err)?;
    infinity_storage::dao::items::loot_rights::insert(ex, root, rights).await.map_err(db_err)?;
    let duration = lifetime_seconds.checked_mul(infinity_core::consts::FILETIME_SECOND)
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("debris duration overflow")))?;
    let deadline = now.checked_add(duration).ok_or_else(|| CallError::Internal(anyhow::anyhow!("debris deadline overflow")))?;
    infinity_storage::dao::items::persistent_debris::insert(ex, &infinity_storage::dao::items::persistent_debris::DebrisMeta {
        root, source_ship_id: ship, killmail_id: Some(killmail_id),
        kind: infinity_storage::dao::items::persistent_debris::DebrisKind::Wreck, created_at: now, expires_at: deadline,
    }).await.map_err(db_err)?;
    crate::scheduler::schedule(ex, &crate::services::inventory::persistent_debris::job(root, deadline)).await.map_err(db_err)?;
    Ok(Some(infinity_storage::dao::killmails::loss::DebrisOutcome { root, expires_at: deadline }))
}

impl Manifest {
    /// Capture only the current post-escape closure and draw each remaining
    /// physical node independently in stable item/charge order. Recovery has
    /// priority and the source hull itself never enters ordinary drops.
    pub(in crate::services) async fn capture(
        ex: &(impl Executor + ?Sized), sde: &Sde, locks: &LockedItems<'_>, root: i64,
        recovered: &[i64], seed: u64, probability: f64,
    ) -> Result<Self, CallError> {
        let mut closure = inventory::descendants(ex, &[root]).await.map_err(db_err)?;
        closure.sort_unstable();
        let retained: BTreeSet<_> = recovered.iter().copied().collect();
        let mut items = Vec::with_capacity(closure.len());
        let mut ships = Vec::new();
        {
            let rows: HashMap<_, _> = locks.rows().iter().map(|row| (row.item_id, row)).collect();
            for id in closure {
                let Some(row) = rows.get(&id).copied() else {
                    return Err(db_err(infinity_storage::Error::StaleSnapshot("loss closure changed")));
                };
                let ty = sde.types.get(row.type_id).ok_or_else(|| db_err(infinity_storage::Error::StaleSnapshot("loss item type missing")))?;
                if !locks.is_write_locked(id) || row.jump_clone_id.is_some() || row.quantity <= 0
                    || row.singleton && row.quantity != 1 && !(ty.category_id == Some(infinity_core::consts::CATEGORY_FIGHTER)
                        && match infinity_storage::dao::fighters::read(ex, id).await.map_err(db_err)? {
                            Some(roster) => infinity_storage::dao::fighters::members::list(ex, id, roster.roster_generation).await.map_err(db_err)?.len() as i64 == row.quantity,
                            None => false,
                        }) {
                    return Err(db_err(infinity_storage::Error::StaleSnapshot("invalid loss item")));
                }
                if ty.category_id == Some(CATEGORY_SHIP) { ships.push(id); }
                let is_recovered = retained.contains(&id);
                let excluded = id == root || is_recovered
                    || row.flag_id == infinity_core::consts::FLAG_HIDDEN_MODIFIERS
                    || (FLAG_RIG_FIRST..=FLAG_RIG_LAST).contains(&row.flag_id)
                    || (FLAG_SUBSYSTEM_FIRST..=FLAG_SUBSYSTEM_LAST).contains(&row.flag_id)
                    || !sde.is_tradable(row.type_id);
                let dropped = if excluded { 0 } else {
                    super::drops::dropped_units(seed, id as u64, row.quantity, probability)
                };
                let destroyed = if is_recovered { 0 } else { row.quantity - dropped };
                items.push(Item { row: row.clone(), dropped, destroyed, recovered: is_recovered });
            }
        }
        let mut charges = Vec::new();
        for (index, charge) in ship::loss_charges(ex, &ships).await.map_err(db_err)?.into_iter().enumerate() {
            let owner = items.binary_search_by_key(&charge.ship, |item| item.row.item_id)
                .map(|index| items[index].row.owner_id)
                .map_err(|_| db_err(infinity_storage::Error::StaleSnapshot("loaded ship missing")))?;
            if charge.quantity <= 0 { return Err(db_err(infinity_storage::Error::StaleSnapshot("invalid loaded quantity"))); }
            if sde.types.get(charge.type_id).is_none() {
                return Err(db_err(infinity_storage::Error::StaleSnapshot("loaded charge type missing")));
            }
            let dropped = if sde.is_tradable(charge.type_id) {
                super::drops::dropped_units(seed, (index as u64) ^ (1_u64 << 63), charge.quantity, probability)
            } else { 0 };
            charges.push(Charge { ship: charge.ship, owner, flag: charge.flag, type_id: charge.type_id,
                binding_owner: charge.binding_owner, dropped, destroyed: charge.quantity - dropped });
        }
        Ok(Self { items, charges })
    }

}

impl Manifest {
    /// Value only units that permanently cease to exist; recovery, escape and
    /// ordinary drops do not contribute to player bounty.
    pub(super) fn destroyed_value(&self, prices: &infinity_sde::prices::Prices) -> f64 {
        let items = self.items.iter().filter(|item| item.row.flag_id != infinity_core::consts::FLAG_HIDDEN_MODIFIERS)
            .map(|item| prices.get(item.row.type_id).map_or(0.0, |price| price.average) * item.destroyed as f64);
        let charges = self.charges.iter()
            .map(|charge| prices.get(charge.type_id).map_or(0.0, |price| price.average) * charge.destroyed as f64);
        items.chain(charges).sum()
    }

    /// Project every visible physical node exactly once into the client's
    /// single contents level. Recovery is displayed as non-dropped but is
    /// excluded separately from the permanently destroyed economic value.
    pub(in crate::services) fn report(&self, root: i64) -> Vec<crate::services::crimewatch::LostItem> {
        use crate::services::crimewatch::LostItem;
        let rows: HashMap<_, _> = self.items.iter().map(|item| (item.row.item_id, item)).collect();
        let mut top = BTreeMap::<i64, LostItem>::new();
        let mut nested = Vec::new();
        for item in &self.items {
            if item.row.item_id == root || item.row.flag_id == infinity_core::consts::FLAG_HIDDEN_MODIFIERS { continue; }
            let value = LostItem { type_id: item.row.type_id, flag: item.row.flag_id, singleton: item.row.singleton,
                dropped: item.dropped, destroyed: if item.recovered { item.row.quantity } else { item.destroyed }, contents: Vec::new() };
            if item.row.location_id == root { top.insert(item.row.item_id, value); }
            else { nested.push((item.row.location_id, value)); }
        }
        for charge in &self.charges {
            let value = LostItem { type_id: charge.type_id, flag: charge.flag, singleton: false,
                dropped: charge.dropped, destroyed: charge.destroyed, contents: Vec::new() };
            nested.push((charge.ship, value));
        }
        let mut flat = Vec::new();
        for (mut parent, value) in nested {
            let mut remaining = rows.len();
            while parent != root && !top.contains_key(&parent) && remaining > 0 {
                remaining -= 1;
                let Some(row) = rows.get(&parent) else { break };
                parent = row.row.location_id;
            }
            if let Some(node) = top.get_mut(&parent) { node.contents.push(value); }
            else { flat.push(value); }
        }
        flat.extend(top.into_values());
        flat
    }

    /// Retain both recovery and dropped rows while the shared deletion path
    /// clears attachments across the complete remaining closure.
    pub(in crate::services) fn retained(&self) -> Vec<i64> {
        self.items.iter().filter(|item| item.recovered || item.dropped > 0)
            .map(|item| item.row.item_id).collect()
    }

    /// Apply real airframe loss before the shared deletion/quantity writes.
    /// Recovery keeps the entire roster; ordinary drops keep the frozen count.
    /// This is part of the caller's original loss transaction, never a replay.
    pub(in crate::services) async fn settle_fighters(
        &self, ex: &(impl Executor + ?Sized), at: i64,
    ) -> Result<(), CallError> {
        for item in &self.items {
            infinity_storage::dao::fighters::physical_loss::retain(ex, item.row.item_id, item.row.quantity,
                if item.recovered { item.row.quantity } else { item.dropped }, at).await.map_err(db_err)?;
        }
        Ok(())
    }

    /// Apply the captured dropped quantities only after `delete_lost` has
    /// cleared attachments. A dropped child retains its parent only when that
    /// parent also dropped; all other branches join the wreck cargo root.
    pub(in crate::services) async fn move_drops(
        &self, ex: &(impl Executor + ?Sized), sde: &Sde, wreck: i64,
    ) -> Result<(), CallError> {
        use infinity_storage::dao::items::{loading::Item as LoadedItem, quantities::{self, QuantityChange}, transfers};
        use infinity_core::consts::FLAG_CARGO;
        let dropped: BTreeSet<_> = self.items.iter().filter(|item| item.dropped > 0)
            .map(|item| item.row.item_id).collect();
        let mut changes = BTreeMap::new();
        for item in self.items.iter().filter(|item| item.dropped > 0 && item.dropped != item.row.quantity) {
            let row = &item.row;
            changes.insert(row.item_id, QuantityChange {
                type_id: row.type_id, expected_quantity: row.quantity, quantity: Some(item.dropped),
                owner_id: row.owner_id, location_id: row.location_id, flag_id: row.flag_id, singleton: row.singleton,
            });
        }
        if !quantities::apply(ex, &changes).await.map_err(db_err)? {
            return Err(db_err(infinity_storage::Error::StaleSnapshot("loss drop quantity changed")));
        }
        let ids: Vec<_> = dropped.iter().copied().collect();
        ship::offline_dropped(ex, &ids).await.map_err(db_err)?;
        for item in &self.items {
            if item.dropped <= 0 || dropped.contains(&item.row.location_id) { continue; }
            let row = &item.row;
            let ty = sde.types.get(row.type_id).ok_or_else(|| db_err(infinity_storage::Error::StaleSnapshot("loss item type missing")))?;
            let loaded = LoadedItem {
                item_id: row.item_id, type_id: row.type_id, owner_id: row.owner_id,
                location_id: row.location_id, flag_id: row.flag_id, quantity: item.dropped,
                singleton: row.singleton, group_id: i64::from(ty.group_id.unwrap_or(0)),
                category_id: i64::from(ty.category_id.unwrap_or(0)), custom_info: None, binding_owner: row.binding_owner,
            };
            if !inventory::move_item(ex, &loaded, wreck, FLAG_CARGO, row.owner_id, row.singleton).await.map_err(db_err)? {
                return Err(db_err(infinity_storage::Error::StaleSnapshot("loss drop custody changed")));
            }
        }
        for charge in &self.charges {
            if charge.dropped <= 0 { continue; }
            let item = transfers::insert(ex, charge.type_id, charge.owner, wreck, FLAG_CARGO, charge.dropped).await.map_err(db_err)?;
            if let Some(owner) = charge.binding_owner {
                infinity_storage::dao::items::soul_bound::bind(ex, item, owner).await.map_err(db_err)?;
            }
        }
        Ok(())
    }
}
