//! Paid catch-up admission and final virtual completion preparation.
//! Frozen goal limits and membership are lower business; native receipt driving
//! and retained registry admission are supplied by the upper caller.
use std::collections::BTreeMap;
use infinity_storage::{Executor, dao::daily_goals::{instances::{self, GoalRow}, periods::{self, Bounds}}};
use super::{ApplyError, state::{self, ReadSet, VirtualState}, prepare::{PreparedChange, MAX_PAYMENT_AFFECTED_GOALS}};
use super::super::{Error, policy::Policy};
/// Four ordinary slots and a bonus are assigned per daily period.
const DAILY_SLOTS: usize = 5;
/// Four base and four Omega slots are assigned per monthly period.
const MONTHLY_SLOTS: usize = 8;

pub async fn preflight(ex: &(impl Executor + ?Sized), owner: i64, bounds: &BTreeMap<(String, i64), i64>, mut eligible: impl FnMut(&str, i64, i64) -> Result<bool, Error>) -> Result<(), ApplyError> {
    let days: Vec<_> = bounds.keys().filter(|(kind, _)| kind == "day").map(|(_, start)| *start).collect();
    let months: Vec<_> = bounds.keys().filter(|(kind, _)| kind == "month").map(|(_, start)| *start).collect();
    let rows = instances::bounded_period_union(ex, owner, &days, &months, (MAX_PAYMENT_AFFECTED_GOALS + 1) as i64).await?;
    if rows.len() > MAX_PAYMENT_AFFECTED_GOALS { return Err(Error::Forbidden.into()); }
    let mut count = rows.len();
    for ((kind, start), end) in bounds {
        let period = periods::get(ex, owner, kind, *start).await?;
        let members = rows.iter().filter(|r| r.kind == *kind && r.period_start == *start).count();
        if period.is_none() {
            if members != 0 { return Err(ApplyError::Reprepare); }
            if !eligible(kind, *start, *end)? { return Err(Error::Unavailable.into()); }
            count += if kind == "day" { DAILY_SLOTS } else { MONTHLY_SLOTS };
            if count > MAX_PAYMENT_AFFECTED_GOALS { return Err(Error::Forbidden.into()); }
        } else if members != if kind == "day" { DAILY_SLOTS } else { MONTHLY_SLOTS } { return Err(ApplyError::Reprepare); }
    }
    Ok(())
}

pub async fn target(ex: &(impl Executor + ?Sized), owner: i64, id: &str, at: i64) -> Result<Bounds, Error> {
    let target = instances::get(ex, owner, id).await?.ok_or(Error::Missing)?;
    let current = periods::bounds(ex, at).await?;
    if target.kind != "day" || target.category != "ordinary" || target.period_start != current.day_start || at < target.period_start || at >= target.period_end || target.voided_at.is_some() { return Err(Error::Forbidden); }
    Ok(current)
}

pub struct PaidPlan<P> { pub target: GoalRow, pub bonus_progress: u64, pub bonus_id: String, pub omega_required: bool, pub paid: Option<PreparedChange<P>> }

pub fn finish<P: Policy>(state: &mut VirtualState<P>, owner: i64, id: &str, current: &Bounds, at: i64) -> Result<PaidPlan<P>, Error> {
    let goal = state.goals.get(id).ok_or(Error::Missing)?;
    let omega_required = goal.meta.snapshot.template.omega_required;
    let mut target = goal.meta.baseline.clone();
    target.progress = goal.goal.progress; target.completed_at = goal.goal.completed_at; target.paid = goal.goal.paid;
    target.revision = goal.goal.revision; target.earned_omega = goal.goal.earned_omega; target.has_unclaimed = goal.goal.has_unclaimed; target.remainder = goal.goal.remainder.clone();
    let bonuses: Vec<_> = state.goals.values().filter(|g| g.meta.baseline.kind == "day" && g.meta.baseline.period_start == current.day_start && g.meta.baseline.category == "bonus").collect();
    if bonuses.len() != 1 { return Err(Error::Unavailable); }
    let bonus_progress = bonuses[0].goal.progress;
    let bonus_id = bonuses[0].meta.baseline.goal_id.clone();
    let paid = if target.completed_at.is_none() {
        let read = ReadSet::capture(owner, state)?;
        let grade = state.grade.clone();
        let change = state::plan_paid(state, id, current.day_start, current.month_start, at)?;
        Some(PreparedChange::new(read, change, grade, at))
    } else { None };
    Ok(PaidPlan { target, bonus_progress, bonus_id, omega_required, paid })
}

/// Retain occurrence slices only when their real period has an eligible policy.
pub async fn retain_fact(ex: &(impl Executor + ?Sized), owner: i64, fact: &mut super::Fact, bounds: &mut BTreeMap<(String, i64), i64>, eligible_days: &mut BTreeMap<i64, bool>, mut resolve: impl FnMut(i64, i64) -> Result<bool, Error>) -> Result<(), Error> {
    if fact.character != owner { return Err(Error::Invalid); }
    let mut retained = Vec::new();
    for slice in std::mem::take(&mut fact.slices) {
        let b = periods::bounds(ex, slice.occurred_at).await?;
        let eligible = if let Some(eligible) = eligible_days.get(&b.day_start) { *eligible } else {
            let eligible = periods::get(ex, owner, "day", b.day_start).await?.is_some() || resolve(b.day_start, b.day_end)?;
            eligible_days.insert(b.day_start, eligible);
            eligible
        };
        if eligible {
            bounds.insert(("day".to_owned(), b.day_start), b.day_end);
            bounds.insert(("month".to_owned(), b.month_start), b.month_end);
            retained.push(slice);
        }
    }
    fact.slices = retained;
    Ok(())
}

pub async fn current_periods(ex: &(impl Executor + ?Sized), owner: i64, current: &Bounds) -> Result<BTreeMap<(String, i64), periods::PeriodRow>, Error> {
    let mut by_period = BTreeMap::new();
    for (kind, start) in [("day", current.day_start), ("month", current.month_start)] {
        let period = periods::get(ex, owner, kind, start).await?.ok_or(Error::Unavailable)?;
        by_period.insert((kind.to_owned(), start), period);
    }
    Ok(by_period)
}
