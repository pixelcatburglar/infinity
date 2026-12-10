//! Guarded keyed Hub and command-node checkpoints against committed source generations.
//! Capture rows mirror the Entosis score observed by space; game sovereignty and
//! organization rows are the authority. Offline progression and ownership claims
//! are not performed here.
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

use {infinity_storage::{dao::{corporations::registry, sovereignty::{capture as dao, sources::SourceChange, structures, systems, campaigns, nodes}}, Executor}, crate::{db::outbox::Outbox}}; use infinity_service::call::{db_err, CallError};
use super::{authority, CaptureObservation, HubPublication, NodePublication, Resources};
use dao::CaptureRow;

#[derive(Debug)]
pub(crate) enum CheckpointOutcome {
    Accepted(CaptureRow),
    Rejected { current: HubPublication, changes: Vec<SourceChange> },
    NodeRejected { node: Option<NodePublication>, changes: Vec<SourceChange> },
}

/// Persist one guarded batch. All dependencies are checked before any score is written.
pub(crate) async fn checkpoint(resources: Resources, observations: Vec<CaptureObservation>) -> Result<Vec<CheckpointOutcome>, CallError> {
    if observations.is_empty() { return Ok(Vec::new()); }
    if !crate::space::sovereignty::is_ready(&resources.world) {
        return Err(db_err(anyhow::anyhow!("sovereignty unavailable")));
    }
    let observations = Arc::new(observations);
    resources.db.transaction(|tx, _: &mut Outbox| {
        let observations = Arc::clone(&observations);
        Box::pin(async move { checkpoint_in(tx, &observations).await })
    }, |result, _| async move { Ok(result) }).await
}

pub(super) async fn checkpoint_in(ex: &(impl Executor + ?Sized), observations: &[CaptureObservation]) -> Result<Vec<CheckpointOutcome>, CallError> {
    checkpoint_mode(ex, observations, true).await
}

/// Settlement shares checkpoint guards without persisting an unaccepted endpoint.
pub(super) async fn validate_in(ex: &(impl Executor + ?Sized), observations: &[CaptureObservation]) -> Result<Vec<CheckpointOutcome>, CallError> {
    checkpoint_mode(ex, observations, false).await
}

async fn checkpoint_mode(ex: &(impl Executor + ?Sized), observations: &[CaptureObservation], persist: bool) -> Result<Vec<CheckpointOutcome>, CallError> {
    let mut order: Vec<_> = (0..observations.len()).collect();
    order.sort_unstable_by_key(|&i| observations[i].target.target_item_id);
    if order.windows(2).any(|w| observations[w[0]].target.target_item_id == observations[w[1]].target.target_item_id) {
        return Err(db_err(anyhow::anyhow!("duplicate checkpoint target")));
    }
    let mut alliances = BTreeSet::new();
    let mut corps = BTreeSet::new();
    let mut characters = BTreeSet::new();
    for contributor in observations.iter().flat_map(|o| &o.contributors) {
        let contributor = &contributor.contributor;
        alliances.insert(contributor.alliance_id);
        corps.insert(contributor.corporation_id);
        characters.insert(contributor.character_id);
    }
    let alliances: Vec<_> = alliances.into_iter().collect();
    let characters: Vec<_> = characters.into_iter().collect();
    let current_orgs: BTreeMap<_, _> = infinity_storage::dao::characters::roles::authorities(ex, &characters).await.map_err(db_err)?
        .into_iter().map(|a| (a.character, a.corporation)).collect();
    corps.extend(current_orgs.values().copied());
    let corps: Vec<_> = corps.into_iter().collect();
    let admitted = registry::lock_admission(ex, &alliances, &corps, &characters).await.map_err(db_err)?;
    let locked_orgs: BTreeMap<_, _> = infinity_storage::dao::characters::roles::authorities(ex, &characters).await.map_err(db_err)?
        .into_iter().map(|a| (a.character, a.corporation)).collect();
    // Discover source identities before taking ordered source-system/campaign guards.
    let mut node_rows = BTreeMap::new();
    let mut campaign_rows = BTreeMap::new();
    let mut source_ids = BTreeSet::new();
    for observation in observations {
        let target = observation.target.target_item_id;
        let node = nodes::read(ex, target).await.map_err(db_err)?;
        if let Some(node) = &node {
            let campaign = campaigns::read(ex, node.campaign_id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
            source_ids.insert(campaign.source_system_id);
            campaign_rows.insert(campaign.campaign_id, campaign);
        } else { source_ids.insert(observation.target.system_id); }
        node_rows.insert(target, node);
    }
    let mut systems = BTreeMap::new();
    for id in source_ids { systems.insert(id, systems::lock(ex, id).await.map_err(db_err)?); }
    for (&id, row) in &mut campaign_rows {
        *row = campaigns::lock(ex, id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
    }
    let mut current = BTreeMap::new();
    for &i in &order {
        let observation = &observations[i];
        let id = observation.target.target_item_id;
        let publication = if let Some(node) = &node_rows[&id] {
            let locked = nodes::lock(ex, id).await.map_err(db_err)?;
            let campaign = campaign_rows[&node.campaign_id].clone();
            let anchor = dao::lock(ex, id).await.map_err(db_err)?;
            CheckpointOutcome::NodeRejected { node: locked.zip(anchor).map(|(node, capture)| NodePublication { node, campaign, capture }), changes: Vec::new() }
        } else {
            let system = systems[&observation.target.system_id].clone();
            let anchor = dao::lock(ex, id).await.map_err(db_err)?;
            if system.hub_item_id != Some(id) {
                CheckpointOutcome::NodeRejected { node: None, changes: Vec::new() }
            } else {
                let hub = structures::snapshots(ex, Some(system.system_id), None).await.map_err(db_err)?.into_iter().next();
                CheckpointOutcome::Rejected { current: HubPublication { system, hub, capture: anchor }, changes: Vec::new() }
            }
        };
        current.insert(id, publication);
    }
    let mut changes = Vec::with_capacity(observations.len());
    let mut valid = admitted && current_orgs == locked_orgs;
    for observation in observations {
        let target = &observation.target;
        let anchor = match &current[&target.target_item_id] {
            CheckpointOutcome::Rejected { current, .. } => {
                let system = &current.system;
                valid &= campaigns::for_hub(ex, target.target_item_id).await.map_err(db_err)?.is_none();
                valid &= system.revision == observation.system_revision && system.ownership_epoch == target.ownership_epoch
                    && system.hub_item_id == Some(target.target_item_id)
                    && system.alliance_id.is_none_or(|defender| target.defender_team == defender)
                    && current.hub.as_ref().is_some_and(|hub| hub.structure.item_id == target.target_item_id
                        && hub.structure.content_namespace == target.content_namespace && hub.structure.content_version == target.content_version);
                current.capture.as_ref()
            }
            CheckpointOutcome::NodeRejected { node, .. } => {
                valid &= node.as_ref().is_some_and(|node| {
                    let campaign = &node.campaign;
                    let source = &systems[&campaign.source_system_id];
                    node.node.system_id == target.system_id && campaign.state == 1
                        && campaign.ownership_epoch == target.ownership_epoch && campaign.source_revision == observation.system_revision
                        && source.revision == campaign.source_revision && source.ownership_epoch == campaign.ownership_epoch
                        && source.hub_item_id == Some(campaign.source_item_id) && source.alliance_id == Some(campaign.defender_id)
                        && target.defender_team == campaign.defender_id && target.content_namespace == campaign.content_namespace
                        && target.content_version == campaign.content_version
                });
                node.as_ref().map(|node| &node.capture)
            }
            CheckpointOutcome::Accepted(_) => unreachable!("unwritten checkpoint"),
        };
        valid &= anchor.is_some_and(|a| a.target_item_id == target.target_item_id
            && a.system_id == target.system_id && a.ownership_epoch == target.ownership_epoch && a.revision == target.revision
            && a.defender_team == target.defender_team && a.content_namespace == target.content_namespace
            && a.content_version == target.content_version && a.capture_time_seconds == target.capture_time_seconds
            && a.defensive_regen_rate == target.defensive_regen_rate && a.checkpoint_interval_ms == target.checkpoint_interval_ms);
        let validation = authority::validate_contributors(ex, &observation.contributors, target.score_sim_time).await?;
        valid &= validation.valid;
        changes.push(validation.changes);
    }
    if !valid {
        return Ok(observations.iter().zip(changes).map(|(o, changes)| match current.remove(&o.target.target_item_id).expect("checkpoint publication") {
            CheckpointOutcome::Rejected { current, .. } => CheckpointOutcome::Rejected { current, changes },
            CheckpointOutcome::NodeRejected { node, .. } => CheckpointOutcome::NodeRejected { node, changes },
            CheckpointOutcome::Accepted(_) => unreachable!("unwritten checkpoint"),
        }).collect());
    }
    if !persist {
        return Ok(observations.iter().map(|observation| {
            let anchor = match &current[&observation.target.target_item_id] {
                CheckpointOutcome::Rejected { current, .. } => current.capture.as_ref(),
                CheckpointOutcome::NodeRejected { node, .. } => node.as_ref().map(|node| &node.capture),
                CheckpointOutcome::Accepted(_) => unreachable!("unwritten checkpoint"),
            };
            CheckpointOutcome::Accepted(anchor.expect("validated capture anchor").clone())
        }).collect());
    }
    let mut accepted = BTreeMap::new();
    for &i in &order {
        let target = &observations[i].target;
        if let Some(CheckpointOutcome::Rejected { current: publication, .. }) = current.get(&target.target_item_id) {
          if let Some(before) = publication.capture.as_ref() {
            if target.defender_team != infinity_core::consts::OWNER_UNOWNED {
                let full = |row: &CaptureRow| row.controlling_team == Some(row.defender_team) && row.score >= 1.0;
                if full(before) != full(target) {
                    infinity_storage::dao::sovereignty::windows::engagement(ex, target.system_id, target.ownership_epoch, target.score_sim_time, full(target)).await.map_err(db_err)?;
                }
            }
        }
        }
        if !dao::checkpoint(ex, target.revision, target).await.map_err(db_err)? {
            return Err(super::stale_error());
        }
        let anchor = dao::read(ex, target.target_item_id).await.map_err(db_err)?
            .ok_or_else(|| db_err(anyhow::anyhow!("checkpoint anchor disappeared")))?;
        accepted.insert(target.target_item_id, anchor);
    }
    Ok(observations.iter().map(|o| CheckpointOutcome::Accepted(accepted[&o.target.target_item_id].clone())).collect())
}
