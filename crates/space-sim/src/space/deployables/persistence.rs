//! Eligible condition and position boundary for one deployable root.
//! Drop is the only lifecycle insert. Prepare and the periodic snapshot both
//! call this boundary. A root whose custody, revision, epoch or pending
//! envelope moved writes neither its condition nor its position. The same
//! guarded transaction also materializes the captured lifecycle projection
//! from its acknowledged revision to the actor's current one, and recognizes
//! that exact target idempotently for a retried committed execution.
use infinity_storage::dao::items::{dogma, parent_locks, positions, space_items::{self, SpaceItem}};
use infinity_storage::Executor;
use infinity_core::consts::dogma::{ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE, ATTR_SHIELD_CHARGE};

use super::Lifecycle;

/// One captured root the caller already proved eligible to persist.
#[derive(Clone, Debug)]
pub(crate) struct EligibleRoot {
    pub item_id: i64,
    pub deployment_id: i64,
    pub location_id: i64,
    pub owner_id: i64,
    pub flag_id: i64,
    pub type_id: i32,
    pub saved: Lifecycle,
    pub current: Lifecycle,
    pub saved_condition_revision: u64,
    pub current_condition_revision: u64,
    pub membership_generation: u64,
    pub position_generation: u64,
    pub previous_position: [f64; 3],
    pub epoch: i64,
    pub position: [f64; 3],
    pub position_version: String,
    pub shield: f64,
    pub armor_damage: f64,
    pub hull_damage: f64,
    pub sampled_at: i64,
}

/// A captured root the generic snapshot must not write or acknowledge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExcludedRoot {
    pub item_id: i64,
}

/// Exact identity a joint write acknowledged. The caller clears only these revisions.
#[derive(Clone, Debug)]
pub(crate) struct WrittenRoot {
    pub item_id: i64,
    pub deployment_id: i64,
    pub membership_generation: u64,
    pub lifecycle_revision: i64,
    pub condition_revision: u64,
    pub epoch: i64,
    pub position: [f64; 3],
    pub position_version: String,
}

fn finite(root: &EligibleRoot) -> bool {
    !root.position_version.is_empty()
        && root.sampled_at > 0
        && root.position.iter().all(|coordinate| coordinate.is_finite())
        && [root.shield, root.armor_damage, root.hull_damage].iter().all(|value| value.is_finite() && *value >= 0.0)
}

/// Which lifecycle projection the locked row currently holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Projection {
    Saved,
    Target,
    Mismatch,
}

fn projection(row: &SpaceItem, root: &EligibleRoot) -> Projection {
    if row.item_id != root.item_id || row.deployment_id != root.deployment_id
        || row.terminal_epoch != root.epoch || row.pending_terminal.is_some() {
        return Projection::Mismatch;
    }
    if row.revision == root.saved.revision && row.phase == root.saved.phase && row.expires_at == root.saved.expires_at {
        Projection::Saved
    } else if row.revision == root.current.revision && row.phase == root.current.phase && row.expires_at == root.current.expires_at {
        Projection::Target
    } else {
        Projection::Mismatch
    }
}

/// Whether a locked lifecycle and UPDATE-held source still match the captured identity.
pub(crate) fn lifecycle_matches(row: &SpaceItem, source: &parent_locks::Parent, root: &EligibleRoot) -> bool {
    projection(row, root) != Projection::Mismatch
        && source.item_id == root.item_id && source.owner_id == root.owner_id
        && source.location_id == root.location_id && i64::from(source.flag_id) == root.flag_id
        && source.type_id == root.type_id && source.singleton && source.quantity == 1
        && source.jump_clone_id.is_none()
}

/// Persist one eligible root under the caller's UPDATE-held physical row.
/// The captured xmin is checked before every write. Saving attributes does
/// not change that token; a later position miss is a transaction error so the
/// condition write cannot commit alone.
pub(crate) async fn write_eligible(ex: &(impl Executor + ?Sized), root: &EligibleRoot, source: &parent_locks::Parent) -> Result<Option<WrittenRoot>, infinity_storage::Error> {
    if !finite(root) || source.item_id != root.item_id || source.type_id != root.type_id
        || source.owner_id != root.owner_id || source.location_id != root.location_id
        || i64::from(source.flag_id) != root.flag_id || !source.singleton || source.quantity != 1
        || source.jump_clone_id.is_some() { return Ok(None); }
    let Some(row) = space_items::lock(ex, root.item_id).await? else { return Ok(None); };
    if !lifecycle_matches(&row, source, root) { return Ok(None); }
    if projection(&row, root) == Projection::Saved && root.saved != root.current {
        if !space_items::materialize_lifecycle(
            ex, root.item_id, root.deployment_id,
            root.saved.revision, root.current.revision, root.epoch,
            root.saved.phase, root.saved.expires_at,
            root.current.phase, root.current.phase_started_at, root.current.phase_ready_at,
            root.current.expires_at, root.current.last_interaction_at,
        ).await? {
            return Ok(None);
        }
        // A reinforced materialization re-ensures its exit deadline in the
        // same commit: the entry already armed it live; this row is the
        // durable recovery and disappears with the phase.
        if root.current.phase == crate::services::ship::deployables::PHASE_REINFORCED {
            let job = infinity_storage::jobs::Job {
                id: crate::services::ship::deployables::jobs::lifecycle_id(root.deployment_id, root.current.revision),
                kind: crate::services::ship::deployables::jobs::LIFECYCLE_KIND.into(),
                due_at: root.current.phase_ready_at,
                payload: serde_json::to_string(&crate::services::ship::deployables::jobs::LifecycleJob {
                    item_id: root.item_id, deployment_id: root.deployment_id,
                    operation: root.current.revision, epoch: root.epoch, location_id: root.location_id,
                }).map_err(|error| infinity_storage::Error::Progress(anyhow::anyhow!("deployable lifecycle job payload: {error}")))?,
            };
            infinity_storage::dao::jobs::ensure_once(ex, &job, infinity_core::time::filetime_now()).await?;
        }
        // A renewal materializes its deadline in the same commit as the dirty
        // projection that created it: the new durable expiry job and the
        // superseded one's retirement land together, never ahead of the row.
        if root.saved.expires_at != root.current.expires_at {
            let job = infinity_storage::jobs::Job {
                id: crate::services::ship::deployables::jobs::expiry_id(root.deployment_id, root.current.expires_at),
                kind: crate::services::ship::deployables::jobs::LIFECYCLE_KIND.into(),
                due_at: root.current.expires_at,
                payload: serde_json::to_string(&crate::services::ship::deployables::jobs::LifecycleJob {
                    item_id: root.item_id, deployment_id: root.deployment_id,
                    operation: 0, epoch: root.epoch, location_id: root.location_id,
                }).map_err(|error| infinity_storage::Error::Progress(anyhow::anyhow!("deployable expiry job payload: {error}")))?,
            };
            infinity_storage::dao::jobs::ensure_once(ex, &job, infinity_core::time::filetime_now()).await?;
            infinity_storage::dao::jobs::cancel(ex, &crate::services::ship::deployables::jobs::expiry_id(root.deployment_id, root.saved.expires_at)).await?;
        }
    }
    let versions = positions::versions(ex, &[root.item_id], source.location_id).await?;
    if versions.get(&root.item_id).is_none_or(|version| version != &root.position_version) { return Ok(None); }
    let conditions = dogma::save_conditions(
        ex, source.location_id, &[ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE],
        &[(root.item_id, [root.shield, root.armor_damage, root.hull_damage], root.sampled_at)],
    ).await?;
    if conditions != vec![root.item_id] { return Err(infinity_storage::Error::StaleSnapshot("deployable condition write missed its locked root")); }
    let version = root.position_version.as_str();
    let written = positions::save_snapshot(
        ex, &[root.item_id], &[version],
        &[root.position[0]], &[root.position[1]], &[root.position[2]], source.location_id,
    ).await?;
    if !written.contains(&root.item_id) { return Err(infinity_storage::Error::StaleSnapshot("deployable position write missed its captured version")); }
    Ok(Some(WrittenRoot {
        item_id: root.item_id, deployment_id: root.deployment_id, membership_generation: root.membership_generation,
        lifecycle_revision: root.current.revision, condition_revision: root.current_condition_revision,
        epoch: root.epoch, position: root.position, position_version: root.position_version.clone(),
    }))
}

/// Roots whose captured identity no longer matches the locked lifecycle and source.
pub(crate) fn excluded(captured: &[EligibleRoot], rows: &[SpaceItem], sources: &[parent_locks::Parent]) -> Vec<ExcludedRoot> {
    captured.iter().filter(|root| {
        let lifecycle = rows.iter().find(|row| row.item_id == root.item_id);
        let source = sources.iter().find(|row| row.item_id == root.item_id);
        match (lifecycle, source) {
            (Some(row), Some(source)) => !lifecycle_matches(row, source, root),
            _ => true,
        }
    }).map(|root| ExcludedRoot { item_id: root.item_id }).collect()
}
