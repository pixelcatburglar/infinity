//! Immutable daily assignment preparation and atomic winning period persistence.
//! Reads retained policy inputs and game daily-goal rows; admission and post-commit transport remain upper.
use std::{collections::HashMap, future::Future};
use infinity_core::binary_amount::BinaryAmount;
use infinity_sde::Sde;
use infinity_storage::{Executor, dao::{characters::persistence, daily_goals::{instances::{self, GoalRow}, periods::{self, Bounds, PeriodRow}, rewards}}};
use super::{frozen, ids, model::{Category, Template}, policy::{AssignInput, Policy}, Error, GoalView};

pub struct EnsureOutcome<P> { pub bounds: Bounds, pub day: Option<PeriodRow>, pub month: Option<PeriodRow>, pub created: bool, pub current: Option<Vec<GoalView>>, pub pins: HashMap<(String, String), P> }
pub struct Prepared<P> { pub period: PeriodRow, goals: Vec<(GoalRow, Vec<rewards::RewardRow>)>, pub policy: P }

pub async fn existing<P>(ex: &(impl Executor + ?Sized), user: i64, character: i64, at: i64) -> Result<EnsureOutcome<P>, Error> {
    if user <= 0 || character <= 0 { return Err(Error::Unauthenticated); }
    if !persistence::owned(ex, user, character).await? { return Err(Error::Forbidden); }
    let bounds = periods::bounds(ex, at).await?;
    let day = periods::get(ex, character, "day", bounds.day_start).await?;
    let month = periods::get(ex, character, "month", bounds.month_start).await?;
    Ok(EnsureOutcome { bounds, day, month, created: false, current: None, pins: HashMap::new() })
}

pub fn prepare<P: Policy>(sde: &Sde, pin: &P, kind: &str, start: i64, end: i64, character: i64, at: i64, generation: i64) -> Result<Prepared<P>, Error> {
    let definitions = pin.definitions().ok_or(Error::Unavailable)?;
    if generation < 0 { return Err(Error::Invalid); }
    let period = PeriodRow { character_id: character, kind: kind.into(), period_start: start, period_end: end, assigned_at: at, generation, namespace: pin.namespace().into(), version: pin.version().into(), revision: 0 };
    let mut templates: Vec<(String, &Template)> = Vec::new();
    if kind == "day" {
        let plan = pin.assign(&AssignInput { entropy: ids::entropy(character, start, pin.version(), generation) })?;
        for (i, key) in plan.keys.iter().enumerate() { templates.push((format!("ordinary:{i}"), definitions.template(key).ok_or(Error::Unavailable)?)); }
        // A QA generation replaces ordinary goals, never the day's single bonus.
        if generation == 0 { templates.push(("bonus".into(), definitions.bonus())); }
    } else {
        for (i, template) in definitions.monthly_base().iter().enumerate() { templates.push((format!("base:{i}"), template)); }
        for (i, template) in definitions.monthly_omega().iter().enumerate() { templates.push((format!("omega:{i}"), template)); }
    }
    let mut goals = Vec::with_capacity(templates.len());
    for (slot, template) in templates {
        let category = match template.category { Category::Ordinary => "ordinary", Category::Bonus => "bonus", Category::Month => "month" };
        let snapshot = frozen::snapshot(sde, template)?;
        let goal = GoalRow { goal_id: ids::goal(character, start, pin.version(), &slot, generation), character_id: character, kind: kind.into(), period_start: start, period_end: end, slot_key: slot, generation, namespace: pin.namespace().into(), version: pin.version().into(), category: category.into(), definition: serde_json::to_string(&snapshot).map_err(anyhow::Error::from)?, target: template.target, progress: 0, remainder: BinaryAmount { coefficient: "0".into(), exponent: 0 }, completed_at: None, earned_omega: false, paid: false, voided_at: None, has_unclaimed: false, revision: 0 };
        let assets = frozen::rewards(&goal, template)?;
        goals.push((goal, assets));
    }
    goals.sort_by(|a,b| a.0.goal_id.cmp(&b.0.goal_id));
    Ok(Prepared { period, goals, policy: pin.clone() })
}

/// The caller's single managed runner owns commit and retry; no effects are sent here.
pub async fn persist<P>(tx: &(impl Executor + ?Sized), character: i64, bounds: Bounds, mut day: Option<PeriodRow>, mut month: Option<PeriodRow>, prepared: &[Prepared<P>]) -> Result<EnsureOutcome<P>, Error> {
    let mut created = false;
    let mut inserted = Vec::new();
    for p in prepared {
        let won = periods::insert(tx, &p.period).await?;
        let winner = if won { created = true; inserted.push(p); p.period.clone() }
            else { periods::get(tx, character, &p.period.kind, p.period.period_start).await?.ok_or(Error::Unavailable)? };
        if p.period.kind == "day" { day = Some(winner); } else { month = Some(winner); }
    }
    let mut all: Vec<_> = inserted.into_iter().flat_map(|p| p.goals.iter()).collect();
    all.sort_by(|a,b| a.0.goal_id.cmp(&b.0.goal_id));
    for (goal, assets) in all {
        if !instances::insert(tx, goal).await? { return Err(anyhow::anyhow!("daily goal identity collision").into()); }
        for asset in assets { if !rewards::insert(tx, character, asset).await? { return Err(anyhow::anyhow!("daily reward identity collision").into()); } }
    }
    Ok(EnsureOutcome { bounds, day, month, created, current: None, pins: HashMap::new() })
}

/// Called deliberately after commit: only the actual winning immutable packages survive.
pub fn winning_pins<P: Clone>(outcome: &mut EnsureOutcome<P>, prepared: &[Prepared<P>]) {
    for p in prepared {
        let winner = if p.period.kind == "day" { &outcome.day } else { &outcome.month };
        if winner.as_ref().is_some_and(|row| row.namespace == p.period.namespace && row.version == p.period.version) {
            outcome.pins.insert((p.period.namespace.clone(), p.period.version.clone()), p.policy.clone());
        }
    }
}

/// Insert a replacement day only after the caller guarded the period generation.
/// Existing earned rewards, payment receipts and the monthly period are untouched.
pub async fn persist_regenerated<P>(tx: &(impl Executor + ?Sized), prepared: &Prepared<P>) -> Result<(), Error> {
    for (goal, assets) in &prepared.goals {
        if !instances::insert(tx, goal).await? { return Err(Error::Unavailable); }
        for asset in assets {
            if !rewards::insert(tx, goal.character_id, asset).await? { return Err(Error::Unavailable); }
        }
    }
    Ok(())
}

/// Real upper assignment admission and runner, borrowed for one operation.
/// Implemented on the runtime owner, not a wrapper carrying an unrelated lifetime.
pub trait Assignments {
    type Pin: Policy;
    type Resources: Sync;
    fn ensure_at(resources: &Self::Resources, user: i64, character: i64, at: i64, notify: bool) -> impl Future<Output = Result<EnsureOutcome<Self::Pin>, Error>> + Send;
}
