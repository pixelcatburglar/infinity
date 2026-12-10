//! Load and validate complete virtual goal unions before acquiring SQL locks.
//! Uses frozen daily tables and retained policy resolution; event drivers stay upper.
use std::{collections::{BTreeMap, HashMap}, sync::Arc};
use infinity_storage::{Executor, dao::{accounts::subscriptions, daily_goals::{instances, periods::PeriodRow, rewards}}};
use super::{state::{GoalMeta, VirtualGoal, VirtualState}, super::{frozen, Error, policy::{Resources, Retained}}};
/// Server policy limiting goal locks in a paid catch-up operation.
pub const MAX_PAYMENT_AFFECTED_GOALS: usize = 13;
/// Server policy limiting receipts in a paid catch-up operation.
pub const MAX_PAYMENT_PENDING_DELIVERIES: usize = 13;

pub async fn load_state<D: Executor + ?Sized, R: Retained + ?Sized>(resources: &Resources<'_, D, R>, user: i64, character: i64, periods: BTreeMap<(String, i64), PeriodRow>, mut pins: HashMap<(String, String), R::Pin>, bounded: bool) -> Result<VirtualState<R::Pin>, Error> {
    let days: Vec<_> = periods.keys().filter(|(kind, _)| kind == "day").map(|(_, start)| *start).collect();
    let months: Vec<_> = periods.keys().filter(|(kind, _)| kind == "month").map(|(_, start)| *start).collect();
    // Retired ordinary generations keep their earned rights, but cannot contribute
    // again. The day's original bonus survives regeneration with its progress floor.
    let limit = if bounded { (MAX_PAYMENT_AFFECTED_GOALS + 1) as i64 } else { i64::MAX };
    let rows = instances::bounded_period_union(resources.db, character, &days, &months, limit).await?;
    if bounded && rows.len() > MAX_PAYMENT_AFFECTED_GOALS { return Err(Error::Forbidden); }
    // Assignment persists four ordinary slots and one bonus, or eight monthly slots.
    for (kind, start) in periods.keys() {
        let members: Vec<_> = rows.iter().filter(|row| &row.kind == kind && row.period_start == *start).collect();
        let slots: &[&str] = match kind.as_str() {
            "day" => &["ordinary:0", "ordinary:1", "ordinary:2", "ordinary:3", "bonus"],
            "month" => &["base:0", "base:1", "base:2", "base:3", "omega:0", "omega:1", "omega:2", "omega:3"],
            _ => return Err(Error::Invalid),
        };
        if members.len() != slots.len() || slots.iter().any(|slot| members.iter().filter(|row| row.slot_key == *slot).count() != 1) { return Err(Error::Unavailable); }
    }
    let ids: Vec<_> = rows.iter().map(|row| row.goal_id.clone()).collect();
    let mut assets = BTreeMap::<String, Vec<_>>::new();
    for reward in rewards::for_goals(resources.db, character, &ids).await? { assets.entry(reward.goal_id.clone()).or_default().push(reward); }
    let mut goals = BTreeMap::new();
    for row in rows {
        let period = periods.get(&(row.kind.clone(), row.period_start)).ok_or(Error::Invalid)?.clone();
        let key = (row.namespace.clone(), row.version.clone());
        if !pins.contains_key(&key) { pins.insert(key.clone(), resources.policies.resolve(&key.0, &key.1)?); }
        let policy = pins.get(&key).ok_or(Error::Unavailable)?.clone();
        let snapshot = frozen::validate(&row)?;
        let id = row.goal_id.clone();
        let meta = GoalMeta { baseline: row, snapshot, rewards: assets.remove(&id).unwrap_or_default(), policy, period };
        goals.insert(id, VirtualGoal::new(Arc::new(meta)));
    }
    let mut bonus_sources = BTreeMap::new();
    for period in periods.values().filter(|p| p.kind == "month") {
        bonus_sources.insert(period.period_start, instances::completed_sources(resources.db, character, period.period_start, period.period_end).await?.into_iter().collect());
    }
    Ok(VirtualState { goals, bonus_sources, grade: subscriptions::by_user(resources.db, user).await? })
}

/// Prepared state owns immutable policy pins and captured grade, never a runtime.
pub struct PreparedChange<P> {
    read: super::state::ReadSet<P>, change: super::state::Change<P>,
    grade: infinity_storage::dao::accounts::subscriptions::CloneGrade, at: i64,
}
impl<P> PreparedChange<P> {
    pub(super) fn new(read: super::state::ReadSet<P>, change: super::state::Change<P>, grade: infinity_storage::dao::accounts::subscriptions::CloneGrade, at: i64) -> Self { Self { read, change, grade, at } }
    pub async fn prelock(&self, tx: &(impl Executor + ?Sized)) -> Result<(), super::ApplyError> { super::apply::prelock(tx, &self.read).await }
    pub async fn apply(&self, tx: &(impl Executor + ?Sized), outbox: &mut impl super::Effects) -> Result<(), super::ApplyError> { super::apply::apply(tx, outbox, self.read.owner, &self.grade, self.at, &self.change).await }
}

/// Per-operation period cache shared across canonical source slices.
pub struct PeriodCache<P> { days: BTreeMap<i64, super::super::assignment::EnsureOutcome<P>> }
impl<P> Default for PeriodCache<P> { fn default() -> Self { Self { days: BTreeMap::new() } } }

pub async fn ensure_fact<A: super::super::assignment::Assignments>(resources: &A::Resources, user: i64, fact: &mut super::Fact, now: i64, cache: &mut PeriodCache<A::Pin>, periods: &mut BTreeMap<(String, i64), PeriodRow>, pins: &mut HashMap<(String, String), A::Pin>) -> Result<Vec<(i64, i64)>, Error> {
    let mut retained = Vec::new();
    let mut pairs = Vec::new();
    for slice in std::mem::take(&mut fact.slices) {
        let day = slice.occurred_at.div_euclid(infinity_core::consts::FILETIME_DAY);
        if !cache.days.contains_key(&day) {
            let notify = day == now.div_euclid(infinity_core::consts::FILETIME_DAY);
            let outcome = A::ensure_at(resources, user, fact.character, slice.occurred_at, notify).await?;
            cache.days.insert(day, outcome);
        }
        let outcome = cache.days.get(&day).ok_or(Error::Invalid)?;
        if outcome.day.is_some() && outcome.month.is_none() { return Err(Error::Unavailable); }
        if let (Some(day), Some(month)) = (&outcome.day, &outcome.month) {
            periods.insert((day.kind.clone(), day.period_start), day.clone());
            periods.insert((month.kind.clone(), month.period_start), month.clone());
            pins.extend(outcome.pins.clone());
            pairs.push((outcome.bounds.day_start, outcome.bounds.month_start));
            retained.push(slice);
        }
    }
    fact.slices = retained;
    Ok(pairs)
}

/// Capture one fact's virtual stage without exposing mutable planner internals.
pub fn prepared_fact<P: super::super::policy::Policy>(owner: i64, state: &mut VirtualState<P>, fact: Option<&super::Fact>, pairs: &[(i64, i64)], at: i64) -> Result<PreparedChange<P>, Error> {
    let read = super::state::ReadSet::capture(owner, state)?;
    let change = match fact { Some(fact) => super::state::plan_fact(state, fact, pairs, at)?, None => super::state::Change::default() };
    Ok(PreparedChange::new(read, change, state.grade.clone(), at))
}

/// An opaque snapshot of the initial paid catch-up serialization boundary.
pub struct LockSet<P>(super::state::ReadSet<P>);
impl<P> LockSet<P> {
    pub fn capture(owner: i64, state: &VirtualState<P>) -> Result<Self, Error> { Ok(Self(super::state::ReadSet::capture(owner, state)?)) }
    pub async fn prelock(&self, tx: &(impl Executor + ?Sized)) -> Result<(), super::ApplyError> { super::apply::prelock(tx, &self.0).await }
}
