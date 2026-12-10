//! Sovereignty Hub ownership, committed actor publications and development
//! indices. The Hub uses `game.sov_*` rows and server-authored sovereignty
//! policy; military and industrial index points accrue from durable NPC-death
//! and mined-volume facts under the retained `sovereignty_indices` policy
//! package (`indices/`). Capital/prime decisions and frozen daily windows share
//! the authored policy and durable scheduler, including durable command-node campaigns.
//! Organization mutations and capture checkpoints are ordered by canonical admission. Business and
//! pure-plan `now` values stay frozen across retries; source invalidation
//! instead samples a per-attempt linearization stamp after the mutation under
//! those guards, rolled back if the attempt aborts.
mod model;
pub(crate) mod authority;
pub(crate) mod policy;
pub(crate) mod deploy;
pub(crate) mod lifecycle;
pub(crate) mod capture;
pub mod recovery;
pub mod jobs;
pub(crate) mod governance;
pub mod indices;
pub(crate) mod notifications;
pub(crate) mod wire;
pub(crate) mod queries;
pub mod windows;
pub mod campaigns;
pub(crate) use model::{CapitalPublication, CaptureContribution, CaptureContributor, CaptureObservation, CommittedPublication, HubPublication, NodePublication, PlacementObstacle, PlacementProof, TransitionKind};
pub use model::Resources;

use {infinity_storage::{dao::sovereignty::sources, Executor}, crate::{db::outbox::Outbox}}; use infinity_service::call::{db_err, CallError};

pub(crate) fn stale_error() -> CallError { CallError::Internal(anyhow::Error::new(model::StalePlan)) }
pub(crate) fn is_stale(error: &CallError) -> bool {
    matches!(error, CallError::Internal(error) if error.downcast_ref::<model::StalePlan>().is_some())
}

/// Validate each distinct persisted authored identity before acquiring any guard.
pub(crate) fn validate_retained(identities: &[(&str, &str)]) -> Result<(), CallError> {
    let unique: std::collections::BTreeSet<_> = identities.iter().copied().collect();
    for (namespace, version) in unique {
        crate::lua::retained_content(namespace, version)?;
    }
    Ok(())
}

/// Invalidate only activated link sources as part of the organization transaction.
pub(crate) async fn invalidate_sources<X: Send>(
    ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, characters: &[i64],
) -> Result<(), CallError> {
    if characters.is_empty() { return Ok(()); }
    let changes = sources::invalidate(ex, characters, infinity_core::time::filetime_now()).await.map_err(db_err)?;
    if !changes.is_empty() {
        outbox.sovereignty(CommittedPublication { sources: changes, ..Default::default() });
    }
    Ok(())
}

#[cfg(all(test, feature = "tests-content"))]
mod tests;
