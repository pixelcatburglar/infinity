//! Shared item custody requests and row locking over the caller's executor.
use infinity_core::consts::CARGO_CONTAINER_GROUPS;
use infinity_storage::dao::items::{deliveries::LineageRow, parent_locks::{self, LockRequest, LockStrength, LockedItems}};
use infinity_storage::Executor;
use infinity_sde::Sde;
use crate::call::{db_err, notify_error, CallError};

pub fn is_ordinary_container(sde: &Sde, type_id: i32) -> bool {
    sde.types.get(type_id).and_then(|ty| ty.group_id).is_some_and(|group| CARGO_CONTAINER_GROUPS.contains(&group))
}

fn is_hull(sde: &Sde, type_id: i32) -> Result<bool, CallError> {
    let ty = sde.types.get(type_id).ok_or_else(|| notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    Ok(ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP))
}

pub fn parent_requests(
    sde: &Sde, parents: impl IntoIterator<Item = (i64, i32)>, hull_strength: LockStrength, nonhull_strength: LockStrength,
) -> Result<Vec<LockRequest>, CallError> {
    parents.into_iter().map(|(item_id, type_id)| Ok(LockRequest {
        item_id,
        strength: if is_hull(sde, type_id)? { hull_strength } else { nonhull_strength },
    })).collect()
}

/// Build requests from already-read lineage; callers own locking and revalidation.
pub fn custody_requests(sde: &Sde, ids: &[i64], lineage: &[LineageRow]) -> Result<Vec<LockRequest>, CallError> {
    let mut requests = Vec::with_capacity(ids.len() + 2 * lineage.len());
    requests.extend(ids.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
    for row in lineage {
        requests.push(LockRequest {
            item_id: row.ancestor.item_id,
            strength: if is_hull(sde, row.ancestor.type_id)? { LockStrength::Update } else { LockStrength::Share },
        });
    }
    for row in lineage {
        if row.office.is_some() || is_ordinary_container(sde, row.ancestor.type_id) {
            requests.push(LockRequest { item_id: row.ancestor.item_id, strength: LockStrength::Update });
        }
    }
    Ok(requests)
}

/// Capture and classify the complete requested set before acquiring any item row.
pub async fn lock_items<'tx>(
    ex: &'tx (impl Executor + ?Sized), sde: &Sde, requests: &[LockRequest], optional_candidates: &[i64],
) -> Result<LockedItems<'tx>, CallError> {
    let refuse = || notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION);
    let mut ids: Vec<_> = requests.iter().map(|request| request.item_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let captured = parent_locks::capture(ex, &ids).await.map_err(db_err)?;
    if optional_candidates.iter().any(|id| ids.binary_search(id).is_err())
        || ids.iter().any(|id| !optional_candidates.contains(id) && !captured.iter().any(|row| row.item_id == *id)) {
        return Err(refuse());
    }
    let mut hulls = Vec::new();
    for row in &captured {
        if is_hull(sde, row.type_id)? { hulls.push(row.item_id); }
    }
    let locks = parent_locks::lock(ex, &hulls, requests).await.map_err(db_err)?;
    if locks.rows().iter().any(|row| !captured.iter().any(|old| old.item_id == row.item_id))
        || captured.iter().any(|old| match locks.row(old.item_id) {
            None => !optional_candidates.contains(&old.item_id),
            Some(row) => row.type_id != old.type_id
                || is_hull(sde, row.type_id).ok() != Some(hulls.contains(&row.item_id))
                || (!optional_candidates.contains(&old.item_id)
                    && !(old.item_id == row.item_id && old.same_metadata(row))),
        }) { return Err(refuse()); }
    Ok(locks)
}
