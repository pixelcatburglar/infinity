//! Coalesced dirty-target checkpoints and frozen endpoint settlement.
//! Hubs and command nodes use the same worker, replay and source guards.
//! The ordinary checkpoint interval is retained; endpoints bypass that delay.
use super::{replay, score, Inflight};
use crate::{services::sovereignty::{capture::{self, CheckpointOutcome}, lifecycle::{self, CaptureOutcome}, HubPublication, NodePublication, Resources}, space::System};
use infinity_core::time::filetime_from_unix_ms;

enum Reply { Checkpoint(CheckpointOutcome), Claim(CaptureOutcome), Refused { msg: String, dict: Vec<(String, marshal::Value)> }, Error }

fn matches(system: &System, target: i64, token: u64) -> bool {
    let Some(state) = system.sovereignty.links.targets.get(&target) else { return false };
    state.inflight.as_ref().is_some_and(|job| job.token == token && state.source_revision == job.system_revision
        && (state.adm.is_some() || system.sovereignty.version == Some((job.epoch, job.system_revision)))
        && state.anchor.as_ref().is_some_and(|row| row.target_item_id == job.target_item_id && row.ownership_epoch == job.epoch && row.revision == job.revision))
}

fn correction(system: &mut System, publication: HubPublication, changes: Vec<infinity_storage::dao::sovereignty::sources::SourceChange>) {
    let version = (publication.system.ownership_epoch, publication.system.revision);
    let target = publication.capture.as_ref().map(|row| row.target_item_id);
    let same = system.sovereignty.version == Some(version) && target.and_then(|id| system.sovereignty.links.targets.get(&id))
        .and_then(|state| state.anchor.as_ref()).zip(publication.capture.as_ref())
        .is_some_and(|(old, new)| old.ownership_epoch == new.ownership_epoch);
    if !same {
        if let Err(error) = super::super::apply(system, publication, false, &[]) { tracing::warn!(target: "infinity_server::space::sovereignty::links::worker", %error, "sovereignty reconciliation failed"); }
        super::invalidate(system, &changes);
        return;
    }
    reconcile(system, publication.capture.expect("matched capture"), changes);
}

fn reconcile(system: &mut System, mut row: infinity_storage::dao::sovereignty::capture::CaptureRow, changes: Vec<infinity_storage::dao::sovereignty::sources::SourceChange>) {
    let target = row.target_item_id;
    let Some(state) = system.sovereignty.links.targets.get_mut(&target) else { return };
    if state.anchor.as_ref().is_some_and(|old| row.revision < old.revision) {
        super::invalidate(system, &changes);
        return;
    }
    if row.score_sim_time < state.opened_at {
        row.score_sim_time = state.opened_at; row.rate = 0.0; row.scoring_team = None; row.blocked = false;
    }
    let through = row.score_sim_time;
    state.anchor = Some(row);
    state.segments.retain(|segment| segment.end > through);
    state.frozen = None;
    state.dirty = true;
    super::invalidate(system, &changes);
    let now = filetime_from_unix_ms(system.now_ms());
    replay::boundary(system, target, now);
}

fn correct_node(system: &mut System, target: i64, node: Option<NodePublication>, changes: Vec<infinity_storage::dao::sovereignty::sources::SourceChange>) {
    if let Some(node) = node {
        let same = system.sovereignty.links.targets.get(&target).is_some_and(|state| state.source_revision == node.campaign.source_revision
            && state.anchor.as_ref().is_some_and(|old| old.ownership_epoch == node.capture.ownership_epoch));
        if same { reconcile(system, node.capture, changes); return; }
        if let Err(error) = super::super::apply_node(system, node, false) { tracing::warn!(target: "infinity_server::space::sovereignty::links::worker", %error, "command node reconciliation failed"); }
    } else { super::super::remove_node(system, target); }
    super::invalidate(system, &changes);
}

fn complete(system: &mut System, target: i64, token: u64, reply: Reply) {
    if !matches(system, target, token) { return; }
    let state = system.sovereignty.links.targets.get_mut(&target).expect("matched target");
    let job = state.inflight.take().expect("matched job");
    match reply {
        Reply::Error => { state.dirty = true; }
        Reply::Refused { msg, dict } => {
            let claimant = state.frozen.take().and_then(|observation| observation.claimant).map(|claimant| claimant.character_id);
            state.endpoint_refused = true;
            state.dirty = true;
            if let Some(character) = claimant {
                system.notify_pilot(character, "OnRemoteMessage", vec![marshal::Value::str(msg), marshal::Value::Dict(dict.into_iter().map(|(key,value)| (marshal::Value::str(key),value)).collect())]);
            }
            while let Some(cycle) = system.sovereignty.links.targets.get(&target).and_then(|state| state.active.values().next()).cloned() {
                super::force(system, &cycle);
                super::stop(system, cycle.contributor.module_id, &cycle.activation);
            }
        }
        Reply::Checkpoint(CheckpointOutcome::Accepted(row)) => {
            if row.target_item_id != job.target_item_id || row.ownership_epoch != job.epoch || row.revision <= job.revision || row.score_sim_time != job.through { state.dirty = true; return; }
            state.segments.retain(|segment| segment.end > job.through);
            state.anchor = Some(row);
            state.frozen = None;
            state.pressure = false;
            state.dirty = !state.segments.is_empty();
            let now = filetime_from_unix_ms(system.now_ms());
            replay::boundary(system, target, now);
        }
        Reply::Checkpoint(CheckpointOutcome::Rejected { current, changes }) | Reply::Claim(CaptureOutcome::Rejected { current, changes }) => correction(system, current, changes),
        Reply::Checkpoint(CheckpointOutcome::NodeRejected { node, changes }) | Reply::Claim(CaptureOutcome::NodeRejected { node, changes }) => correct_node(system, target, node, changes),
        Reply::Claim(CaptureOutcome::Claimed) => { state.frozen = None; }
    }
}

fn prepare(system: &mut System, target: i64) -> Option<(u64, bool, crate::services::sovereignty::CaptureObservation)> {
    if system.sovereignty.campaigns.iter().any(|campaign| campaign.source_item_id == target && matches!(campaign.state, 0 | 1)) { return None; }
    let now_ms = system.now_ms();
    let now = filetime_from_unix_ms(now_ms);
    let state = system.sovereignty.links.targets.get_mut(&target)?;
    let row = state.current.as_mut()?;
    if state.frozen.is_none() {
        let boundary = state.segments.iter().any(|s| s.end > row.score_sim_time && s.end <= now || s.start > row.score_sim_time && s.start <= now)
            || score::capture_timestamp(row).is_some_and(|endpoint| endpoint <= now);
        if boundary { replay::boundary(system, target, now); }
        else {
            let controlling = row.controlling_team;
            let previous_score = row.score;
            score::advance(row, now);
            state.dirty |= row.score != previous_score;
            if row.controlling_team != controlling {
                let changed = row.clone();
                state.dirty = true;
                replay::publish(system, &changed);
            }
        }
    }
    super::refresh_windows(system);
    let state = system.sovereignty.links.targets.get_mut(&target)?;
    let claim = state.frozen.is_some();
    if state.inflight.is_some() || (!state.dirty && !claim) || (!claim && now_ms < state.deadline_ms) { return None; }
    let row = state.current.clone()?;
    let observation = state.frozen.clone().unwrap_or_else(|| replay::observation(state, row, state.source_revision, None));
    system.sovereignty.links.next_token = system.sovereignty.links.next_token.wrapping_add(1);
    let token = system.sovereignty.links.next_token;
    state.deadline_ms = now_ms.saturating_add(observation.target.checkpoint_interval_ms.max(1));
    state.inflight = Some(Inflight { token, target_item_id: target, epoch: observation.target.ownership_epoch,
        system_revision: observation.system_revision, revision: observation.target.revision, through: observation.target.score_sim_time });
    Some((token, claim, observation))
}

pub(super) fn tick(system: &mut System) {
    if !super::ready(system) { return; }
    let first_token = system.sovereignty.links.next_token;
    let mut work = Vec::new();
    let mut previous = None;
    loop {
        let target = match previous {
            None => system.sovereignty.links.targets.keys().next().copied(),
            Some(last) => system.sovereignty.links.targets.range((std::ops::Bound::Excluded(last), std::ops::Bound::Unbounded)).next().map(|(&id, _)| id),
        };
        let Some(target) = target else { break };
        previous = Some(target);
        if let Some((token, claim, observation)) = prepare(system, target) { work.push((target, token, claim, observation)); }
    }
    if work.is_empty() { return; }
    let batch_size = work.len() as u64;
    let weak = system.world.clone();
    let system_id = system.id;
    if !system.try_defer(async move {
        let Some(world) = weak.upgrade() else { return };
        let resources = Resources { db: world.db().clone(), sde: world.sde().clone(), world: world.clone() };
        let mut checkpoints = Vec::new();
        let mut pending = Vec::new();
        for (target, token, claim, observation) in work {
            if !claim { checkpoints.push(observation); pending.push((target, token)); continue; }
            let reply = match lifecycle::claim(resources.clone(), observation).await {
                Ok(result) => Reply::Claim(result),
                Err(infinity_service::call::CallError::User { msg, dict }) => Reply::Refused { msg, dict },
                Err(error) => { tracing::warn!(target: "infinity_server::space::sovereignty::links::worker", ?error, "sovereignty settlement failed"); Reply::Error }
            };
            world.post(system_id, move |system| complete(system, target, token, reply));
        }
        if pending.is_empty() { return; }
        match capture::checkpoint(resources, checkpoints).await {
            Ok(results) if results.len() == pending.len() => {
                for ((target, token), result) in pending.into_iter().zip(results) {
                    world.post(system_id, move |system| complete(system, target, token, Reply::Checkpoint(result)));
                }
            }
            result => {
                tracing::warn!(target: "infinity_server::space::sovereignty::links::worker", ?result, "sovereignty checkpoint failed");
                for (target, token) in pending { world.post(system_id, move |system| complete(system, target, token, Reply::Error)); }
            }
        }
    }) {
        for state in system.sovereignty.links.targets.values_mut() {
            if state.inflight.as_ref().is_some_and(|job| {
                let offset = job.token.wrapping_sub(first_token); offset > 0 && offset <= batch_size
            }) { state.inflight = None; state.dirty = true; }
        }
    }
}

pub(super) fn close(system: &mut System) {
    for state in system.sovereignty.links.targets.values_mut() { state.inflight = None; }
}

#[cfg(all(test, feature = "tests-space"))] mod tests;
