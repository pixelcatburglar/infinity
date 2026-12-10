//! Outside-lock preparation of complete corporation and freelance candidates.
//! Source envelopes, policy nonmatches and complete commitment intervals remain
//! dependencies. Preparation never claims a receipt or acknowledges a source.
use infinity_storage::dao::{projects::{self, ParticipantRow, ProjectRow}, corporations::registry};
use infinity_core::binary_amount::rational::{self, RationalAmount};
use crate::{lua::content::{PinnedPolicy, corporation_projects::{model::Limit, policy}}, progress::EventEnvelope};
use super::{amount, source::{self, SourceFact}, super::{Error, Resources, model}};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct VirtualState {
    rows: BTreeMap<String, ProjectRow>,
    participants: BTreeMap<(String, i64), Option<ParticipantRow>>,
    tenures: BTreeMap<i64, Option<registry::Tenure>>,
}

pub(super) struct Candidate {
    pub row: ProjectRow,
    pub participant: Option<ParticipantRow>,
    pub _policy: PinnedPolicy,
    pub progress: u64,
    pub remainder: RationalAmount,
    pub changed: bool,
    pub applied_at: Option<i64>,
    pub intervals: Vec<projects::freelance::Interval>,
}
pub(super) struct PreparedSource {
    pub corporation: Option<i64>,
    pub facts: Vec<SourceFact>,
    pub candidates: Vec<Candidate>,
    pub tenure: Option<registry::Tenure>,
    pub candidate_ids: Vec<String>,
}
impl PreparedSource {
    pub(super) async fn rows(ex: &(impl infinity_storage::Executor + ?Sized), corporation: Option<i64>, actor: i64) -> Result<Vec<ProjectRow>, Error> {
        let mut rows = match corporation { Some(corporation) => projects::instances::candidates(ex, corporation).await?, None => Vec::new() };
        for id in projects::freelance::candidate_ids(ex, actor).await? {
            if !rows.iter().any(|row| row.id == id) {
                rows.push(projects::instances::get(ex, &id).await?.ok_or(Error::Conflict)?);
            }
        }
        rows.sort_by(|a,b| a.id.cmp(&b.id));
        Ok(rows)
    }
    /// All Lua evaluation and authoritative snapshot reads happen before locks.
    pub(super) async fn prepare(resources: &Resources, event: &EventEnvelope, state: &mut VirtualState) -> Result<Self, Error> {
        let facts = source::map(event, &resources.sde)?;
        let corporation = facts.first().and_then(|fact| fact.corporation);
        if facts.iter().any(|fact| fact.corporation != corporation) { return Err(Error::Invalid); }
        let mut candidates = Vec::new();
        let mut tenure = None;
        let mut candidate_ids = Vec::new();
        if let Some(first) = facts.first() {
            let actor = first.actor;
            if facts.iter().any(|fact| fact.actor != actor) { return Err(Error::Invalid); }
            if !state.tenures.contains_key(&actor) {
                state.tenures.insert(actor, registry::current_tenure(&resources.db, actor).await?);
            }
            tenure = state.tenures.get(&actor).copied().flatten();
            let eligible = corporation.is_some_and(|corporation| tenure.is_some_and(|current| current.corporation_id == corporation));
            let snapshot = Self::rows(&resources.db, corporation, actor).await?;
            candidate_ids = snapshot.iter().map(|row| row.id.clone()).collect();
            let mut rows = Vec::with_capacity(snapshot.len());
            for row in snapshot {
                rows.push(state.rows.entry(row.id.clone()).or_insert(row).clone());
            }
            for row in rows {
                let draft = model::draft(&row)?;
                let pin = resources.policies.resolve(&row.namespace, &row.version)?;
                let create = policy::prepare_existing(&pin, &draft)?;
                let intervals = projects::freelance::intervals(&resources.db, std::slice::from_ref(&row.id)).await?;
                let freelance = row.namespace == "freelance_projects";
                let mut matched = Vec::with_capacity(facts.len());
                let mut implants = Vec::with_capacity(facts.len());
                for fact in &facts {
                    let plan = policy::prepare_match(&pin, &draft.configuration, &fact.fact)?;
                    matched.push(create.enabled && plan.matched);
                    implants.push(plan.include_implants);
                }
                let participant_key = (row.id.clone(), actor);
                if !state.participants.contains_key(&participant_key) {
                    state.participants.insert(participant_key.clone(), projects::participants::get(&resources.db, &row.id, actor).await?);
                }
                let participant = state.participants.get(&participant_key).cloned().flatten();
                let mut progress = row.progress;
                let previous_carry = participant.as_ref().map(|value| &value.remainder);
                let mut remainder = previous_carry.cloned().unwrap_or_default();
                let personal = participant.as_ref().map_or(0, |value| value.progress);
                let personal_room = match draft.participation { Some(Limit::Limited(limit)) => limit.saturating_sub(personal), _ => u64::MAX };
                let mut remaining = row.target.saturating_sub(progress).min(personal_room);
                let mut applied_at = None;
                for (index, fact) in facts.iter().enumerate() {
                    if (!freelance && !eligible) || !matched[index] { continue; }
                    for action in &fact.actions {
                        if action.at < row.created_at || row.deadline.is_some_and(|deadline| action.at >= deadline) { continue; }
                        if freelance {
                            if !intervals.iter().any(|interval| interval.character_id == actor
                                && interval.joined_at <= action.at && interval.left_at.is_none_or(|left| action.at < left)) { continue; }
                        } else if tenure.and_then(|current| current.tenure_start).is_some_and(|start| action.at < start) { continue; }
                        if remaining == 0 { break; }
                        let mut increment = amount::action(&action.amount, draft.configuration.method, &draft.multiplier, implants[index])?;
                        if let Some(cap) = create.per_action_cap { increment = increment.capped(cap)?; }
                        let (accepted, carry) = rational::accumulate_capped(&remainder, &increment, remaining)?;
                        progress += accepted;
                        remaining -= accepted;
                        remainder = carry;
                        applied_at = Some(applied_at.map_or(action.at, |at: i64| at.max(action.at)));
                    }
                }
                let changed = applied_at.is_some() && (progress != row.progress
                    || previous_carry.map_or(remainder.coefficient != "0", |previous| *previous != remainder));
                if changed {
                    if progress != row.progress {
                        let current = state.rows.get_mut(&row.id).ok_or(Error::Conflict)?;
                        current.progress = progress;
                        current.revision += 1;
                    }
                    state.participants.insert(participant_key, Some(ParticipantRow {
                        project_id: row.id.clone(), character_id: actor,
                        progress: personal + (progress - row.progress),
                        revision: participant.as_ref().map_or(0, |value| value.revision + 1),
                        remainder: remainder.clone(),
                    }));
                }
                candidates.push(Candidate { row, participant, _policy: pin, progress, remainder, applied_at, changed, intervals });
            }
        }
        Ok(Self { corporation, facts, candidates, tenure, candidate_ids })
    }
}
