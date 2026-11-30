//! Trusted inventory destination values and custody mode; callers must obtain fresh
//! authorization separately for client-selected endpoints. No access is granted here.

/// Item ownership may differ from the actual parent owner used for capacity and custody.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Destination {
    pub item_owner: i64,
    pub capacity_owner: i64,
    pub location: i64,
    pub flag: i32,
}

impl Destination {
    pub(crate) fn owned(owner: i64, location: i64, flag: i32) -> Self {
        Self { item_owner: owner, capacity_owner: owner, location, flag }
    }
}

/// A whole take acquires all descendants; ordinary deposits preserve custody.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::services) enum Custody { Preserve, TakeSubtree }

use infinity_storage::dao::items::{deliveries::Ancestor, loading::Item, parent_locks::{LockedItems, Parent}};
use infinity_service::call::{notify_error, CallError};

#[derive(Clone)]
pub(in crate::services) struct ParentSnapshot {
    pub item: Item,
    pub ancestry: Vec<Ancestor>,
}

/// A revalidated view of parents held by the caller's item-lock token.
pub(crate) struct ParentGuard<'locks, 'tx> {
    parents: Vec<i64>,
    locks: &'locks LockedItems<'tx>,
}

impl<'locks, 'tx> ParentGuard<'locks, 'tx> {
    pub(in crate::services) fn revalidate(
        locks: &'locks LockedItems<'tx>, snapshots: &[ParentSnapshot],
    ) -> Result<Self, CallError> {
        let refuse = || notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION);
        let mut parents = Vec::with_capacity(snapshots.len());
        for snapshot in snapshots {
            let item = &snapshot.item;
            if item.category_id == i64::from(infinity_core::consts::CATEGORY_SHIP) { return Err(refuse()); }
            let row = locks.row(item.item_id).ok_or_else(refuse)?;
            if row.jump_clone_id.is_some() || !row.matches_item_metadata(item)
                || snapshot.ancestry.iter().any(|old| !locks.row(old.item_id).is_some_and(|row|
                    row.jump_clone_id.is_none() && row.type_id == old.type_id && row.owner_id == old.owner_id
                        && row.location_id == old.location_id && row.flag_id == old.flag_id
                        && row.quantity == old.quantity && row.singleton == old.singleton)) {
                return Err(refuse());
            }
            parents.push(item.item_id);
        }
        Ok(Self { parents, locks })
    }

    pub(in crate::services) fn contains_parent(&self, id: i64) -> bool { self.parents.contains(&id) }
    pub(in crate::services) fn uses_locks(&self, locks: &LockedItems<'_>) -> bool { std::ptr::eq(self.locks, locks) }
    pub(in crate::services) fn rows(&self) -> &[Parent] { self.locks.rows() }
}
