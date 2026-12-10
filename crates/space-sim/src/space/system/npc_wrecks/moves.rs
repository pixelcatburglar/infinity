//! Atomic actor-only loot moves. Single and multi-selection calls use one
//! touched-row plan, retaining automatic merging, partial quantities, rights,
//! capacity and source/destination audiences. Nothing here persists loot.
use super::*;
use std::collections::BTreeMap;
use crate::services::inventory::{hold_storage, is_internal_modifier_flag};
use crate::services::inventory::movement::{classify_move_flag, item_destination_flag};
use infinity_core::consts::{IX_FLAG, IX_LOCATION_ID, IX_OWNER_ID, IX_STACK_SIZE, MAX_STACK_QUANTITY};
use infinity_service::items::{item_change_dict, removed_payload};

struct MovePlan {
    source: Item,
    quantity: i64,
    destination: i64,
    flag: i32,
    merge: Option<i64>,
    new_id: Option<i64>,
}

impl System {
    pub(super) fn npc_wreck_move(&mut self, identity: &Identity, expected: &NpcWreckIdentity,
        item: i64, quantity: i64, destination: NpcWreckIdentity, flag: i32) -> Result<Option<i64>, CallError> {
        self.admit_npc_move_root(identity, &destination)?;
        if destination.root == expected.root {
            let source = self.npc_wrecks.roots.get(&expected.root).and_then(|entry| entry.items.iter().find(|row| row.item_id == item)).ok_or_else(denied)?;
            if quantity > 0 && quantity < source.quantity {
                let parent = &self.npc_wrecks.roots[&destination.root].item;
                if parent.owner_id != identity.char_id || is_internal_modifier_flag(flag)
                    || item_destination_flag(parent.category_id, Some(flag)) != Some(flag)
                    || classify_move_flag(source.category_id, flag) != (flag, false) { return Err(denied()); }
                // Same-root splitting already has its own owner/capacity rule.
                return self.npc_wreck_split(identity, expected.root, item, quantity, Some(flag));
            }
        }
        self.apply_npc_moves(identity, &[(expected.clone(), item, quantity)], destination, flag)
    }

    pub(crate) fn move_npc_loot_many(&mut self, identity: &Identity, ids: &[i64], source: Option<i64>, destination: i64, requested: Option<i32>) -> Result<(), CallError> {
        let destination = match self.npc_wreck_view(identity, destination) {
            NpcWreckLookup::Ready(view) => view,
            NpcWreckLookup::Refused(error) => return Err(error),
            NpcWreckLookup::Busy(_) => return Err(busy()),
            _ => return Err(denied()),
        };
        let defaulted = item_destination_flag(destination.root.category_id, requested).ok_or_else(denied)?;
        let mut selected = Vec::with_capacity(ids.len());
        let mut flag = None;
        for &id in ids {
            let npc = match self.npc_loot_source(identity, id, source) {
                NpcWreckLookup::Ready(npc) => npc,
                NpcWreckLookup::Refused(error) => return Err(error),
                NpcWreckLookup::Busy(_) => return Err(busy()),
                _ => return Err(denied()),
            };
            let (resolved, fitting) = classify_move_flag(npc.item.category_id, defaulted);
            if fitting || flag.is_some_and(|flag| flag != resolved) { return Err(denied()); }
            flag = Some(resolved);
            selected.push((npc.wreck.identity, npc.item.item_id, npc.item.quantity));
        }
        if let Some(flag) = flag { self.apply_npc_moves(identity, &selected, destination.identity, flag)?; }
        Ok(())
    }

    fn admit_npc_move_root(&self, identity: &Identity, expected: &NpcWreckIdentity) -> Result<(), CallError> {
        if self.structure_access_held(expected.root) { return Err(busy()); }
        if !Arc::ptr_eq(&expected.incarnation, &self.npc_wrecks.incarnation) { return Err(denied()); }
        let entry = self.npc_wrecks.roots.get(&expected.root).ok_or_else(denied)?;
        if entry.claim.is_some() || entry.ball_departed { return Err(busy()); }
        if expected.revision != entry.revision || expected.token != entry.token || !self.ball_token_current(expected.token)
            || !self.npc_wreck_admit(identity, entry) { return Err(denied()); }
        Ok(())
    }

    fn apply_npc_moves(&mut self, identity: &Identity, selected: &[(NpcWreckIdentity, i64, i64)], destination: NpcWreckIdentity, flag: i32) -> Result<Option<i64>, CallError> {
        let dest = destination.root;
        self.admit_npc_move_root(identity, &destination)?;
        let dest_entry = &self.npc_wrecks.roots[&dest];
        if dest_entry.item.owner_id != identity.char_id { return Err(denied()); }
        let dest_type = dest_entry.item.type_id;
        let sde = self.sde().ok_or_else(|| CallError::Internal(anyhow::anyhow!("SDE unavailable")))?;
        let dest_category = sde.types.get(dest_type).and_then(|ty| ty.category_id).map(i64::from).unwrap_or(0);
        if is_internal_modifier_flag(flag) || item_destination_flag(dest_category, Some(flag)) != Some(flag) { return Err(denied()); }
        let capacity = if infinity_service::items::custody::is_ordinary_container(sde, dest_type) { Some(hold_storage::static_capacity(sde, dest_type)?) } else { None };
        let volume = |row: &Item| sde.types.get(row.type_id).and_then(|ty| ty.volume).unwrap_or(0.0) * row.quantity.max(0) as f64;
        let mut used: f64 = if capacity.is_some() { dest_entry.items.iter().map(volume).sum() } else { 0.0 };
        // Only touched rows are projected. Existing destination rows are borrowed,
        // not cloned, and no actor inventory or notification state is copied.
        let mut updated = BTreeMap::<(i64, i64), Item>::new();
        let mut plans = Vec::with_capacity(selected.len());
        let mut consequences = BTreeMap::new();
        let caller = self.loot_caller(identity.char_id, identity.corp_id);
        for (expected, item, quantity) in selected {
            self.admit_npc_move_root(identity, expected)?;
            let root = expected.root;
            let source = updated.get(&(root, *item)).or_else(|| self.npc_wrecks.roots[&root].items.iter().find(|row| row.item_id == *item)).cloned().ok_or_else(denied)?;
            if *quantity <= 0 || *quantity > source.quantity || classify_move_flag(source.category_id, flag) != (flag, false) { return Err(denied()); }
            if root == dest {
                if source.owner_id != identity.char_id || *quantity != source.quantity { return Err(denied()); }
                updated.insert((root, *item), Item { flag_id: flag, ..source.clone() });
                plans.push(MovePlan { source, quantity: *quantity, destination: dest, flag, merge: None, new_id: None });
                continue;
            }
            if !consequences.contains_key(&root) {
                consequences.insert(root, self.loot_admission(&self.npc_wrecks.roots[&root], &caller, infinity_core::time::filetime_now())?);
            }
            let candidates = dest_entry.items.iter().map(|row| updated.get(&(dest, row.item_id)).unwrap_or(row))
                .chain(updated.iter().filter(|((root, id), _)| *root == dest && !dest_entry.items.iter().any(|row| row.item_id == *id)).map(|(_, row)| row));
            let target = candidates.filter(|row| row.quantity > 0 && row.type_id == source.type_id && row.owner_id == identity.char_id && row.flag_id == flag && !row.singleton).min_by_key(|row| row.item_id).cloned();
            let planned = target.as_ref().map_or(*quantity, |row| (*quantity).min(MAX_STACK_QUANTITY - row.quantity));
            if planned <= 0 { return Err(denied()); }
            if let Some(capacity) = capacity {
                used += sde.types.get(source.type_id).and_then(|ty| ty.volume).unwrap_or(0.0) * planned as f64;
                if !capacity.is_finite() || used > capacity {
                    return Err(infinity_service::call::user_error(messages::MSG_NOT_ENOUGH_CARGO_SPACE, vec![]));
                }
            }
            updated.insert((root, *item), Item { quantity: source.quantity - planned, ..source.clone() });
            if let Some(target) = &target {
                updated.insert((dest, target.item_id), Item { quantity: target.quantity + planned, ..target.clone() });
            } else {
                updated.insert((dest, *item), Item { location_id: dest, owner_id: identity.char_id, flag_id: flag, quantity: planned, ..source.clone() });
            }
            plans.push(MovePlan { source, quantity: planned, destination: dest, flag, merge: target.map(|row| row.item_id), new_id: None });
        }
        let partials = plans.iter().filter(|plan| plan.source.location_id != dest && plan.merge.is_none() && plan.quantity < plan.source.quantity).count();
        let Some(ids) = self.npc_wrecks.draw_ids(partials) else { self.npc_wreck_ensure_ids(); return Err(busy()); };
        let mut ids = ids.into_iter();
        for plan in &mut plans {
            if plan.source.location_id != dest && plan.merge.is_none() && plan.quantity < plan.source.quantity { plan.new_id = ids.next(); }
        }
        let result = plans.iter().find_map(|plan| plan.new_id);
        let mut payloads = BTreeMap::<i64, Vec<(Value, Value)>>::new();
        let mut empty_before = BTreeMap::new();
        for plan in plans {
            let root = plan.source.location_id;
            let dest = plan.destination;
            empty_before.entry(root).or_insert(self.npc_wrecks.roots[&root].items.is_empty());
            empty_before.entry(dest).or_insert(self.npc_wrecks.roots[&dest].items.is_empty());
            if root == dest {
                if plan.source.flag_id == plan.flag { continue; }
                let entry = self.npc_wrecks.roots.get_mut(&root).expect("planned root");
                let row = entry.items.iter_mut().find(|row| row.item_id == plan.source.item_id).expect("planned source");
                row.flag_id = plan.flag;
                payloads.entry(root).or_default().push((infinity_service::items::item_row(row), item_change_dict([(IX_LOCATION_ID, Value::Int(root)), (IX_FLAG, Value::Int(i64::from(plan.source.flag_id)))])));
                entry.revision = entry.revision.saturating_add(1);
                continue;
            }
            let entry = self.npc_wrecks.roots.get_mut(&root).expect("planned source root");
            let index = entry.items.iter().position(|row| row.item_id == plan.source.item_id).expect("planned source");
            if plan.quantity == plan.source.quantity {
                payloads.entry(root).or_default().push(removed_payload(entry.items.remove(index)));
                self.npc_wrecks.child_to_root.remove(&plan.source.item_id);
            } else {
                let row = &mut entry.items[index];
                row.quantity -= plan.quantity;
                payloads.entry(root).or_default().push((infinity_service::items::item_row(row), item_change_dict([(IX_STACK_SIZE, Value::Int(plan.source.quantity))])));
            }
            entry.revision = entry.revision.saturating_add(1);
            let entry = self.npc_wrecks.roots.get_mut(&dest).expect("planned destination");
            if let Some(merge) = plan.merge {
                let row = entry.items.iter_mut().find(|row| row.item_id == merge).expect("planned merge");
                let old = row.quantity;
                row.quantity += plan.quantity;
                payloads.entry(dest).or_default().push((infinity_service::items::item_row(row), item_change_dict([(IX_STACK_SIZE, Value::Int(old))])));
            } else {
                let moved = Item { item_id: plan.new_id.unwrap_or(plan.source.item_id), location_id: dest, owner_id: identity.char_id, flag_id: plan.flag, quantity: plan.quantity, ..plan.source.clone() };
                let mut change = vec![(IX_LOCATION_ID, Value::Int(root)), (IX_FLAG, Value::Int(i64::from(plan.source.flag_id)))];
                if plan.source.owner_id != identity.char_id { change.push((IX_OWNER_ID, Value::Int(plan.source.owner_id))); }
                payloads.entry(dest).or_default().push((infinity_service::items::item_row(&moved), item_change_dict(change)));
                self.npc_wrecks.child_to_root.insert(moved.item_id, dest);
                entry.items.push(moved);
                entry.items.sort_by_key(|row| row.item_id);
            }
            entry.revision = entry.revision.saturating_add(1);
        }
        for plan in consequences.into_values().flatten() { let applied = plan.apply_in_actor(self); consequences::finish(self, &plan, applied); }
        for (root, payloads) in payloads {
            let row = &self.npc_wrecks.roots[&root].item;
            self.npc_wreck_emit(root, row.type_id, row.flag_id, payloads);
        }
        for (root, empty) in empty_before { self.npc_wreck_refresh_is_empty(root, empty); }
        self.npc_wreck_ensure_ids();
        Ok(result)
    }
}
