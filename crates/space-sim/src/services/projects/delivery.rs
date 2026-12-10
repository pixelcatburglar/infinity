//! Whole-batch office delivery matching and allocation over retained project policies.
//! Mirrors the Projects inventory controller. Candidate rows, personal limits and
//! rejected policy decisions are prepared outside locks, then revalidated together.
//! The caller owns admission, custody, physical moves and the single transaction.
use std::collections::BTreeMap;
use infinity_storage::{Executor, dao::{corporations::registry, projects::{self, ParticipantRow, ProjectRow}}};
use infinity_service::call::CallError;
use infinity_core::{binary_amount::rational::RationalAmount, messages};
use marshal::Value;
use crate::{db::outbox::Outbox, lua::content::corporation_projects::{model::{Draft, Fact, Filter, Limit, Method}, policy}};
use super::{Error, Resources, model, rewards};

struct Candidate {
    row: ProjectRow,
    participant: Option<ParticipantRow>,
    draft: Draft,
    cap: Option<u64>,
    matches: BTreeMap<i32, bool>,
}
/// Input order is the physical batch order; allocation order is always project order.
pub(crate) struct PreparedBatch {
    actor: i64,
    corporation: i64,
    corporation_name: String,
    candidates: Vec<Candidate>,
    items: Vec<(i32, u64)>,
    source: String,
}
pub(crate) struct Allocation {
    projects: Vec<(ProjectRow, u64, RationalAmount)>,
    actor: i64,
    source: String,
}
impl PreparedBatch {
    /// No admission, market, item or project lock may be held while this runs Lua.
    pub(crate) async fn prepare(resources: &Resources, actor: i64, corporation: i64, office: i64, items: Vec<(i32, u64)>) -> Result<Self, Error> {
        let corporation_name = registry::corporation(&resources.db, corporation).await?
            .filter(|row| !row.deleted).ok_or(Error::Forbidden)?.name;
        let rows: Vec<_> = projects::instances::candidates(&resources.db, corporation).await?.into_iter().filter(|row| row.namespace == super::NAMESPACE).collect();
        let mut candidates = Vec::with_capacity(rows.len());
        let types: std::collections::BTreeSet<_> = items.iter().map(|&(kind, _)| kind).collect();
        for row in rows {
            let draft = model::draft(&row)?;
            let pin = resources.policies.resolve(&row.namespace, &row.version)?;
            let create = policy::prepare_existing(&pin, &draft)?;
            if !create.valid { return Err(Error::Unavailable); }
            let mut matches = BTreeMap::new();
            for &kind in &types {
                let fact = Fact { method: Method::DeliverItem, fields: BTreeMap::from([
                    (Filter::ItemType, vec![i64::from(kind)]), (Filter::Office, vec![office]),
                ]) };
                let plan = policy::prepare_match(&pin, &draft.configuration, &fact)?;
                matches.insert(kind, create.enabled && plan.matched);
            }
            let participant = projects::participants::get(&resources.db, &row.id, actor).await?;
            candidates.push(Candidate { row, participant, draft, cap: create.per_action_cap, matches });
        }
        Ok(Self { actor, corporation, corporation_name, candidates, items, source: model::new_id()? })
    }

    /// Caller first acquires the shared namespace/project admission boundary.
    pub(crate) async fn prelock_in(&self, tx: &(impl Executor + ?Sized)) -> Result<(), Error> {
        let ids: Vec<_> = self.candidates.iter().map(|candidate| candidate.row.id.clone()).collect();
        let locked = projects::instances::lock_sorted(tx, &ids).await?;
        if locked.len() != self.candidates.len()
            || locked.iter().zip(&self.candidates).any(|(row, candidate)| *row != candidate.row) {
            return Err(Error::Conflict);
        }
        self.revalidate_in(tx).await
    }

    /// Includes nonmatching candidates and new/deleted candidates, not only winners.
    pub(crate) async fn revalidate_in(&self, tx: &(impl Executor + ?Sized)) -> Result<(), Error> {
        let current: Vec<_> = projects::instances::candidates(tx, self.corporation).await?.into_iter().filter(|row| row.namespace == super::NAMESPACE).collect();
        if current.len() != self.candidates.len()
            || current.iter().zip(&self.candidates).any(|(row, candidate)| *row != candidate.row) {
            return Err(Error::Conflict);
        }
        for candidate in &self.candidates {
            if projects::participants::get(tx, &candidate.row.id, self.actor).await? != candidate.participant {
                return Err(Error::Conflict);
            }
        }
        Ok(())
    }

    /// Compute the entire schedule before the first physical split or domain write.
    pub(crate) fn allocate(&self, at: i64, now: i64) -> Result<Allocation, CallError> {
        let mut order: Vec<_> = self.candidates.iter().collect();
        order.sort_unstable_by(|a, b| (a.row.deadline.is_none(), a.row.deadline, a.row.created_at, &a.row.id)
            .cmp(&(b.row.deadline.is_none(), b.row.deadline, b.row.created_at, &b.row.id)));
        let mut left: Vec<_> = self.items.iter().map(|&(_, quantity)| quantity).collect();
        let mut allocated = Vec::new();
        for candidate in order {
            if candidate.row.created_at > at || candidate.row.deadline.is_some_and(|deadline| deadline <= at.max(now)) { continue; }
            let personal = candidate.participant.as_ref().map_or(0, |row| row.progress);
            let personal_left = match candidate.draft.participation {
                Some(Limit::Limited(limit)) => limit.saturating_sub(personal), _ => u64::MAX,
            };
            let mut room = candidate.row.target.saturating_sub(candidate.row.progress)
                .min(personal_left).min(candidate.cap.unwrap_or(u64::MAX));
            let mut accepted = 0;
            for (index, &(kind, _)) in self.items.iter().enumerate() {
                if candidate.matches.get(&kind) != Some(&true) { continue; }
                let take = left[index].min(room);
                left[index] -= take;
                room -= take;
                accepted += take;
            }
            if accepted > 0 {
                let remainder = candidate.participant.as_ref().map(|participant| participant.remainder.clone()).unwrap_or_default();
                allocated.push((candidate.row.clone(), accepted, remainder));
            }
        }
        let mut totals = BTreeMap::<i32, (u128, u128)>::new();
        for (index, &(kind, quantity)) in self.items.iter().enumerate() {
            let (requested, accepted) = totals.entry(kind).or_default();
            *requested += u128::from(quantity);
            *accepted += u128::from(quantity - left[index]);
        }
        for (kind, (quantity, expected)) in totals {
            if quantity != expected {
                return Err(self.refusal(kind, (expected > 0).then_some((quantity, expected))));
            }
        }
        // Allocation priority is independent of the canonical SQL write order.
        allocated.sort_unstable_by(|(left, _, _), (right, _, _)| left.id.cmp(&right.id));
        Ok(Allocation { projects: allocated, actor: self.actor, source: self.source.clone() })
    }

    pub(crate) fn refusal(&self, kind: i32, quantity: Option<(u128, u128)>) -> CallError {
        let mut dict = vec![
            ("containerName".into(), Value::unicode(messages::projects::HANGAR_NAME)),
            ("corpName".into(), Value::unicode(&self.corporation_name)),
            ("item".into(), Value::Int(i64::from(kind))),
        ];
        let msg = if let Some((quantity, expected)) = quantity {
            dict.push(("quantity".into(), quantity_value(quantity)));
            dict.push(("expectedQuantity".into(), quantity_value(expected)));
            messages::MSG_CANNOT_MOVE_QUANTITY_TO_GOAL_DELIVERIES
        } else { messages::MSG_CANNOT_MOVE_TYPE_TO_GOAL_DELIVERIES };
        CallError::User { msg: msg.into(), dict }
    }
}
impl Allocation {
    pub(crate) async fn apply_in<E: Send>(self, tx: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, at: i64) -> Result<(), Error> {
        for (project, quantity, remainder) in self.projects {
            if project.deadline.is_some_and(|deadline| deadline <= infinity_core::time::filetime_now()) { return Err(Error::Conflict); }
            rewards::accept_in(tx, outbox, &project, self.actor, project.progress + quantity, &remainder, &self.source, at).await?;
        }
        Ok(())
    }
}

/// Python longs retain aggregate batch quantities beyond one physical stack.
fn quantity_value(value: u128) -> Value {
    if let Ok(value) = i64::try_from(value) { return Value::Int(value); }
    let mut bytes = value.to_le_bytes().to_vec();
    bytes.push(0);
    Value::BigLong(bytes)
}
