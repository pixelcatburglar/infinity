//! Chronological replay of paid intervals from the last committed capture anchor.
//! Entosis score interpolation mirrors the client controller; interval provenance
//! comes from actor-owned paid cycles. A completed cycle includes its endpoint, but
//! a source change at that endpoint supersedes it before claimant selection.
//! Offline progression is not supported.
use super::{score, Segment, TargetState as State};
use {infinity_storage::dao::sovereignty::{capture::CaptureRow, sources::SourceChange}, crate::{services::sovereignty::{CaptureContribution, CaptureContributor, CaptureObservation}, space::System}};

use infinity_core::consts::sovereignty::ATTACKING_TEAM;

fn teams(segments: &[Segment], at: i64, defender: i64) -> (Option<i64>, bool) {
    let mut team = None;
    for segment in segments.iter().filter(|s| s.start <= at && at < s.end) {
        let candidate = side(segment.contributor.alliance_id, defender);
        if team.is_some_and(|t| t != candidate) { return (None, true); }
        team = Some(candidate);
    }
    (team, false)
}

fn side(alliance: i64, defender: i64) -> i64 {
    if defender != infinity_core::consts::OWNER_UNOWNED && alliance != defender { ATTACKING_TEAM }
    else { alliance }
}

fn eligible(state: &State, segment: &Segment) -> bool {
    !state.watermarks.get(&segment.contributor.character_id)
        .is_some_and(|&revision| revision > segment.contributor.source_revision)
}

fn replay(state: &State, anchor: &CaptureRow, until: i64) -> (CaptureRow, Option<CaptureContributor>) {
    let segments = &state.segments;
    let mut row = anchor.clone();
    let until = until.max(row.score_sim_time);
    let mut at = row.score_sim_time;
    loop {
        let (team, blocked) = teams(segments, at, row.defender_team);
        score::select(&mut row, team, blocked);
        if let Some(adm) = state.adm { row.rate /= adm; }
        let next = segments.iter().flat_map(|s| [s.start, s.end]).filter(|&t| t > at && t < until).min().unwrap_or(until);
        if row.score >= 1.0 && row.rate > 0.0 {
            if state.adm.is_some() && team.is_none() && !blocked && row.controlling_team == Some(row.defender_team) { return (row, None); }
            if let Some(segment) = segments.iter().find(|s| s.start <= at && at < s.end && Some(side(s.contributor.alliance_id, row.defender_team)) == team && eligible(state, s)) {
                return (row, Some(segment.contributor.clone()));
            }
            row.score_sim_time = next;
        } else if let Some(endpoint) = score::advance(&mut row, next) {
            if state.adm.is_some() && team.is_none() && !blocked && row.controlling_team == Some(row.defender_team) { return (row, None); }
            if let Some(segment) = segments.iter().find(|s| s.start < endpoint && s.end >= endpoint && Some(side(s.contributor.alliance_id, row.defender_team)) == row.scoring_team && eligible(state, s)) {
                return (row, Some(segment.contributor.clone()));
            }
            at = endpoint;
            continue;
        }
        if next == until && at == until { break; }
        at = next;
    }
    let (team, blocked) = teams(segments, until, row.defender_team);
    score::select(&mut row, team, blocked);
    if let Some(adm) = state.adm { row.rate /= adm; }
    (row, None)
}

pub(super) fn observation(state: &State, row: CaptureRow, system_revision: i64, claimant: Option<CaptureContributor>) -> CaptureObservation {
    let start = state.anchor.as_ref().map_or(row.score_sim_time, |a| a.score_sim_time);
    let mut contributors: Vec<CaptureContribution> = Vec::new();
    for segment in &state.segments {
        if segment.start > row.score_sim_time || segment.end <= start || segment.end <= segment.start { continue; }
        let through = segment.end.min(row.score_sim_time);
        if let Some(proof) = contributors.iter_mut().find(|v| v.contributor == segment.contributor) {
            proof.through = proof.through.max(through);
        } else {
            contributors.push(CaptureContribution { contributor: segment.contributor.clone(), through });
        }
    }
    CaptureObservation { target: row, system_revision, contributors, claimant }
}

pub(super) fn publish(system: &mut System, row: &CaptureRow) {
    let id = row.target_item_id;
    let value = super::super::entity::score_value(row);
    system.command(id, move |ball, stamp, _| {
        if let Some((_, score)) = ball.slim.iter_mut().find(|(key, _)| *key == "entosis_score") { *score = value; }
        vec![crate::space::event(stamp, "OnSlimItemChange", vec![marshal::Value::Int(id), ball.slim_item()])]
    });
}

pub(super) fn boundary(system: &mut System, target: i64, until: i64) {
    if system.sovereignty.campaigns.iter().any(|campaign| campaign.source_item_id == target && matches!(campaign.state, 0 | 1)) { return; }
    let Some(state) = system.sovereignty.links.targets.get_mut(&target) else { return };
    if state.frozen.is_some() { return; }
    let Some(anchor) = state.anchor.as_ref() else { return };
    let (row, claimant) = replay(state, anchor, until);
    let changed = state.current.as_ref().is_none_or(|old| old.controlling_team != row.controlling_team || old.scoring_team != row.scoring_team || old.rate != row.rate || old.blocked != row.blocked || row.score_sim_time < old.score_sim_time || (old.score - row.score).abs() > 1e-12 && until == old.score_sim_time);
    let defender_endpoint = state.adm.is_some_and(|adm| row.rate > 0.0 && row.rate == row.defensive_regen_rate / adm)
        && row.controlling_team == Some(row.defender_team) && row.score >= 1.0;
    let endpoint = !state.endpoint_refused && (defender_endpoint || claimant.is_some()
        && (state.adm.is_some() || row.defender_team == infinity_core::consts::OWNER_UNOWNED || row.controlling_team != Some(row.defender_team)));
    if endpoint && state.frozen.is_none() {
        state.frozen = Some(observation(state, row.clone(), state.source_revision, claimant));
    }
    state.dirty |= changed || endpoint || row.score_sim_time > anchor.score_sim_time && !state.segments.is_empty();
    state.current = Some(row.clone());
    super::refresh_windows(system);
    if changed || endpoint { publish(system, &row); }
}

pub(super) fn invalidate(system: &mut System, changes: &[SourceChange]) {
    let mut targets = Vec::new();
    for (&target, state) in &mut system.sovereignty.links.targets {
        let mut changed = state.frozen.as_ref().and_then(|observation| observation.claimant.as_ref())
            .is_some_and(|claimant| changes.iter().any(|change| change.character_id == claimant.character_id && change.revision > claimant.source_revision));
        for segment in &mut state.segments {
            for change in changes {
                if segment.contributor.character_id == change.character_id && segment.contributor.source_revision < change.revision && segment.end > change.effective_at {
                    segment.end = change.effective_at.max(segment.start);
                    changed = true;
                }
            }
        }
        if changed {
            state.frozen = None;
            state.dirty = true;
            targets.push(target);
        }
    }
    let now = infinity_core::time::filetime_from_unix_ms(system.now_ms());
    for target in targets { boundary(system, target, now); }
}

#[cfg(all(test, feature = "tests-space"))] mod tests;
