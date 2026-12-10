//! Canonical station source custody and physical escrow moves.
//! Reuses inventory reachability, parent-lock classification, binding checks and
//! the existing split/move primitives; escrow never manufactures replacement goods.
use std::sync::Arc;
use infinity_core::consts::{FLAG_HANGAR, IX_FLAG, IX_LOCATION_ID, IX_OWNER_ID, IX_STACK_SIZE};
use infinity_service::{identity::Identity, items::{custody, load_items, notify_corp_item_change, notify_owner_item_change}, call::CallError};
use infinity_storage::{Executor, dao::items::{self, deliveries::LineageRow, loading::{Item, ItemQuery}, parent_locks::LockedItems}};
use crate::{db::outbox::Outbox, services::{inventory::{access::Container, destination::{Custody, Destination}, movement, reachability::{Endpoint, Reachability}}, projects::{Error, Resources}}};
use marshal::Value;

pub(in crate::services::projects::freelance) struct Physical {
    pub item: Item,
    lineage: Vec<LineageRow>,
    reach: Reachability,
    station: i64,
}
impl Physical {
    pub(in crate::services::projects::freelance) async fn capture(resources: &Resources, identity: &Identity, item: Item, station: i64) -> Result<Self, Error> {
        let lineage = items::deliveries::ancestry_many(&resources.db, &[item.item_id]).await?;
        let reach = Reachability::capture(identity, &resources.db, &resources.world, identity.system_id, &[
            Endpoint { location: item.location_id, flag: item.flag_id }, Endpoint { location: station, flag: FLAG_HANGAR },
        ]).await?;
        Ok(Self { item, lineage, reach, station })
    }
    pub(in crate::services::projects::freelance) async fn lock_in<'tx>(&self, tx: &'tx (impl Executor + ?Sized), sde: &infinity_sde::Sde) -> Result<LockedItems<'tx>, Error> {
        let requests = custody::custody_requests(sde, &[self.item.item_id], &self.lineage)?;
        Ok(custody::lock_items(tx, sde, &requests, &[]).await?)
    }
    pub(in crate::services::projects::freelance) async fn validate_in(&self, tx: &(impl Executor + ?Sized), resources: &Resources, identity: &Identity, corporation: i64, locks: &LockedItems<'_>) -> Result<(), Error> {
        if !locks.row(self.item.item_id).is_some_and(|row| row.jump_clone_id.is_none() && row.matches_item_metadata(&self.item))
            || items::deliveries::ancestry_many(tx, &[self.item.item_id]).await? != self.lineage { return Err(Error::Conflict); }
        // The boundary admits only non-singleton goods; the canonical locked
        // metadata comparison above preserves that admission until the move.
        if !resources.sde.is_tradable(self.item.type_id)
            || !infinity_service::soul_bound::transfer_allowed(tx, &[self.item.item_id], corporation).await? { return Err(Error::Forbidden); }
        let hangar = Container::Hangar { station_id: self.station, owner_id: identity.char_id };
        if movement::authority::authorize_move(tx, &resources.sde, identity, &self.reach, &self.item,
            Some(self.item.location_id), &hangar, Some(FLAG_HANGAR), false, None).await?.is_none() { return Err(Error::Forbidden); }
        Ok(())
    }
    pub(in crate::services::projects::freelance) async fn escrow_in(&self, tx: &(impl Executor + ?Sized), resources: &Resources, outbox: &mut Outbox, locks: &LockedItems<'_>, quantity: i64, escrow: i64) -> Result<i64, Error> {
        let available = infinity_service::item_volume::stack_size(self.item.singleton, self.item.quantity);
        let mut child = Outbox::default();
        let moved = movement::move_core(tx, &resources.sde, &mut child, &self.item,
            &Destination::owned(self.item.owner_id, escrow, FLAG_HANGAR),
            (quantity < available).then_some(quantity), Custody::Preserve, locks, None, None, self.item.owner_id).await?.ok_or(Error::Conflict)?;
        outbox.append_routed(child, |notice| crate::services::inventory::notifications::route_target(notice, self.item.owner_id, None));
        Ok(moved)
    }
}

/// Worker-only relocation of a locked escrow row. Public movement rejects this
/// reservation by design. Both existing DAO primitives preserve instance bindings,
/// custom info and names; a failed guard rolls back the worker's entire transaction.
pub(in crate::services::projects::freelance) async fn move_in(tx: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, outbox: &mut Outbox, item: &Item, quantity: i64, destination: Destination) -> Result<i64, Error> {
    let available = infinity_service::item_volume::stack_size(item.singleton, item.quantity);
    if quantity <= 0 || quantity > available { return Err(Error::Conflict); }
    let id = if quantity < available {
        let id = items::inventory::split(tx, item, quantity, destination.item_owner, destination.location, destination.flag, false).await?.ok_or(Error::Conflict)?;
        let left = Item { quantity: item.quantity - quantity, ..item.clone() };
        notify_owner_item_change(outbox, &left, item.owner_id, [(IX_STACK_SIZE, Value::Int(item.quantity))]);
        id
    } else {
        if !items::inventory::move_item(tx, item, destination.location, destination.flag, destination.item_owner, item.singleton).await? { return Err(Error::Conflict); }
        item.item_id
    };
    let moved = load_items(tx, sde, ItemQuery::Id(id)).await?.pop().ok_or(Error::Conflict)?;
    let changes = vec![(IX_LOCATION_ID, Value::Int(item.location_id)), (IX_FLAG, Value::Int(i64::from(item.flag_id))), (IX_OWNER_ID, Value::Int(item.owner_id))];
    // Always remove the original owner's escrow cache; corporate viewers receive
    // only the final authorized delivery inventory, never the hidden custody root.
    notify_owner_item_change(outbox, &moved, item.owner_id, changes.clone());
    if destination.item_owner != item.owner_id {
        notify_corp_item_change(tx, outbox, &moved, changes).await.map_err(|e: CallError| Error::from(e))?;
    }
    Ok(id)
}
