//! Clone and implant cleanup for a ship that is actually disappearing.
//!
//! Discovery happens before the first character or item lock. The preparation
//! exposes the sorted owners and the final item requests; the caller merges
//! both into its own lock plan. Revalidation and deletion run only after that
//! caller holds the shared locks. Boarding, storing and launching a ship do
//! not use this path, and neither does a genuine escape survivor.

use infinity_core::messages;

use infinity_storage::dao::characters::clones::{self as clone_dao, CloneRow};
use infinity_storage::dao::items::clones as item_dao;
use infinity_storage::dao::items::loading::ItemQuery;
use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength, LockedItems};
use {infinity_storage::Executor, crate::db::outbox::Outbox};
use infinity_sde::Sde;
use infinity_service::items::load_items;
use infinity_service::call::{db_err, notify_error, CallError};

use super::lifecycle;

/// `notificationconst.py` `notificationTypeJumpCloneDeletedMsg1`.
const CLONE_DELETED: i32 = 56;
/// `notificationconst.py` `notificationTypeJumpCloneDeletedMsg2`.
const CLONE_DESTROYED: i32 = 57;
/// `notificationconst.py` `groupMisc`, which contains both notices.
const CLONE_NOTIFICATION_GROUP: i32 = 4;

/// Why the carried clones disappear. The persistent notice uses the fields
/// the client formatter already reads.
#[derive(Clone, Copy)]
pub(crate) enum CarrierCloneLoss {
    HostLost,
    CaptainEvicted { destroyer: i64 },
    Consumed { destroyer: i64 },
}

/// One captured implant row: the identity a later locked row must still carry.
struct CarriedImplant { item_id: i64, type_id: i32, owner_id: i64, location_id: i64 }

/// One captured carrier hull: the owner, type and location the cleanup is
/// authorized against once the caller holds its locks.
struct CarriedHull { item_id: i64, type_id: i32, owner_id: i64, location_id: i64 }

struct Carried { clone: CloneRow, implants: Vec<CarriedImplant>, types: Vec<i32> }

/// Discovery result for one cleanup. Captured without holding a lock.
pub(crate) struct CarrierPreparation {
    carriers: Vec<i64>,
    hulls: Vec<CarriedHull>,
    carried: Vec<Carried>,
    characters: Vec<i64>,
    requests: Vec<LockRequest>,
}

impl CarrierPreparation {
    /// Read the carriers, their carried clones and those clones' implants. This
    /// acquires no lock and takes no character or item ID from the caller.
    pub(crate) async fn capture_tx(ex: &(impl Executor + ?Sized), sde: &Sde, carriers: &[i64]) -> Result<Self, CallError> {
        let mut carriers: Vec<_> = carriers.to_vec();
        carriers.sort_unstable();
        carriers.dedup();
        if carriers.is_empty() {
            return Ok(Self { carriers, hulls: Vec::new(), carried: Vec::new(), characters: Vec::new(), requests: Vec::new() });
        }
        let mut hulls = Vec::with_capacity(carriers.len());
        for &carrier in &carriers {
            let hull = load_items(ex, sde, ItemQuery::Id(carrier)).await.map_err(db_err)?.into_iter().next()
                .ok_or_else(|| notify_error(messages::JUMP_CLONE_NOT_FOUND))?;
            if !hull.singleton { return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND)); }
            hulls.push(CarriedHull { item_id: hull.item_id, type_id: hull.type_id, owner_id: hull.owner_id, location_id: hull.location_id });
        }
        let clones = clone_dao::carrier_clones(ex, &carriers).await.map_err(db_err)?;
        let mut carried = Vec::with_capacity(clones.len());
        for clone in clones {
            if clone.kind != clone_dao::CloneLocation::Ship || !carriers.contains(&clone.location_id) {
                return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND));
            }
            let implants: Vec<_> = item_dao::list(ex, clone.owner_id, clone.clone_id).await.map_err(db_err)?
                .into_iter()
                .map(|item| CarriedImplant { item_id: item.item_id, type_id: item.type_id, owner_id: clone.owner_id, location_id: clone.owner_id })
                .collect();
            carried.push(Carried { types: implants.iter().map(|item| item.type_id).collect(), implants, clone });
        }
        let mut characters: Vec<_> = carried.iter().map(|row| row.clone.owner_id).collect();
        characters.sort_unstable();
        characters.dedup();
        let mut requests: Vec<_> = carriers.iter().copied().chain(carried.iter().flat_map(|row| row.implants.iter().map(|item| item.item_id)))
            .map(|item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
        requests.sort_by_key(|request| request.item_id);
        requests.dedup_by_key(|request| request.item_id);
        Ok(Self { carriers, hulls, carried, characters, requests })
    }
    /// Owners the caller must union into its character locks, ascending.
    pub(crate) fn character_ids(&self) -> &[i64] { &self.characters }
    /// Final item requests the caller merges before its first item lock.
    pub(crate) fn item_requests(&self) -> &[LockRequest] { &self.requests }
    /// Confirm the captured hulls and implants are still the locked rows with
    /// the same owner, type and location.
    pub(crate) fn revalidate_tx(&self, locked: &LockedItems<'_>) -> Result<(), CallError> {
        for hull in &self.hulls {
            let row = locked.row(hull.item_id).ok_or_else(|| notify_error(messages::JUMP_CLONE_NOT_FOUND))?;
            if !locked.has_update_intent(hull.item_id) || row.type_id != hull.type_id
                || row.owner_id != hull.owner_id || row.location_id != hull.location_id || !row.singleton {
                return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND));
            }
        }
        for carried in &self.carried {
            for implant in &carried.implants {
                let row = locked.row(implant.item_id).ok_or_else(|| notify_error(messages::JUMP_CLONE_NOT_FOUND))?;
                if row.owner_id != implant.owner_id || row.type_id != implant.type_id
                    || row.location_id != implant.location_id || row.jump_clone_id != Some(carried.clone.clone_id) {
                    return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND));
                }
            }
        }
        Ok(())
    }
    /// The clone set must still be exactly what discovery captured: a clone or
    /// implant added or removed since then refuses the cleanup instead of
    /// deleting a different set.
    pub(in crate::services) async fn revalidate_set_tx(&self, ex: &(impl Executor + ?Sized)) -> Result<(), CallError> {
        if self.carriers.is_empty() { return Ok(()); }
        let current = clone_dao::carrier_clones(ex, &self.carriers).await.map_err(db_err)?;
        if current.len() != self.carried.len() { return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND)); }
        for (row, carried) in current.iter().zip(&self.carried) {
            if row.clone_id != carried.clone.clone_id || row.owner_id != carried.clone.owner_id
                || row.location_id != carried.clone.location_id || row.kind != carried.clone.kind {
                return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND));
            }
            let implants = item_dao::list(ex, row.owner_id, row.clone_id).await.map_err(db_err)?;
            if implants.len() != carried.implants.len()
                || implants.iter().zip(&carried.implants).any(|(item, captured)| item.item_id != captured.item_id || item.type_id != captured.type_id) {
                return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND));
            }
        }
        Ok(())
    }

    /// Drop carriers inside the original subtree of a successfully escaped hull.
    pub(in crate::services) fn exclude_escaped(&mut self, original: &[infinity_storage::dao::items::parent_locks::Parent], survivor: i64) {
        let survives = |mut id| {
            for _ in 0..=original.len() {
                if id == survivor { return true; }
                let Ok(index) = original.binary_search_by_key(&id, |row| row.item_id) else { return false };
                id = original[index].location_id;
            }
            false
        };
        self.carriers.retain(|id| !survives(*id));
        self.hulls.retain(|hull| !survives(hull.item_id));
        self.carried.retain(|row| !survives(row.clone.location_id));
    }
}

/// Delete the captured clones and implants and post one persistent notice per
/// owner. The caller has locked every exposed character and item request.
pub(crate) async fn destroy_carried_tx<E: Send>(
    ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, sde: &Sde,
    prepared: &CarrierPreparation, locked: &LockedItems<'_>, cause: CarrierCloneLoss, now: i64,
) -> Result<(), CallError> {
    prepared.revalidate_tx(locked)?;
    prepared.revalidate_set_tx(ex).await?;
    for row in &prepared.carried {
        lifecycle::destroy_clone_and_implants_tx(ex, outbox, row.clone.owner_id, &row.clone).await?;
        let hull = prepared.hulls.binary_search_by_key(&row.clone.location_id, |hull| hull.item_id)
            .ok().map(|index| &prepared.hulls[index]).ok_or_else(|| notify_error(messages::JUMP_CLONE_NOT_FOUND))?;
        notice(ex, outbox, &row.clone, &row.types, hull.owner_id, cause, now).await?;
    }
    let _ = sde;
    Ok(())
}

async fn notice<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, clone: &CloneRow, types: &[i32], location_owner: i64, cause: CarrierCloneLoss, _now: i64) -> Result<(), CallError> {
    let (type_id, destroyer) = match cause {
        CarrierCloneLoss::HostLost => (CLONE_DELETED, None),
        CarrierCloneLoss::CaptainEvicted { destroyer } | CarrierCloneLoss::Consumed { destroyer } => (CLONE_DESTROYED, Some(destroyer)),
    };
    let types = types.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(",");
    let destroyer = destroyer.map(|id| format!(", destroyerID: {id}")).unwrap_or_default();
    let data = format!("{{locationOwnerID: {location_owner}, locationID: {}, typeIDs: [{types}]{destroyer}}}", clone.location_id);
    infinity_service::notifications::post(ex, outbox, clone.owner_id, type_id, CLONE_NOTIFICATION_GROUP, location_owner, &data).await
}

pub(crate) async fn notice_for<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, clone: &CloneRow, types: &[i32], location_owner: i64, cause: CarrierCloneLoss, now: i64) -> Result<(), CallError> {
    notice(ex, outbox, clone, types, location_owner, cause, now).await
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
