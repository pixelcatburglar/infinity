//! Bounded, outside-lock preparation of a paid completion and pending deliveries.
//! The daily-goal client pays against the current day; source facts retain their
//! occurrence periods and recorded content. Receipts remain in the progress driver.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use crate::{dao::progress::{self as journal, DeliveryState}, lua::content::PinnedPolicy, progress::{ApplyError, DeliveryKey, EventEnvelope, PreparedDelivery}, services::daily_goals::{activation, Error, Resources}};
use infinity_storage::dao::daily_goals::instances;
use infinity_social::daily_goals::progress::{self as domain, Fact, payment as business, prepare::{LockSet, PeriodCache, MAX_PAYMENT_PENDING_DELIVERIES}};
use crate::db::Transaction;
use super::{effects::apply_error, prepare::{self, ConcretePreparedDelivery, PreparedChange}, source};

pub(crate) enum BatchError { Reprepare, Domain(Error) }
impl From<Error> for BatchError { fn from(value: Error) -> Self { Self::Domain(value) } }
impl From<infinity_storage::Error> for BatchError { fn from(value: infinity_storage::Error) -> Self { Self::Domain(value.into()) } }
impl From<infinity_service::call::CallError> for BatchError { fn from(value: infinity_service::call::CallError) -> Self { Self::Domain(value.into()) } }

struct Pending { key: DeliveryKey, event: EventEnvelope, fact: Option<Fact>, pairs: Vec<(i64, i64)> }

/// A snapshot owns the complete initial lock set and successive virtual stages.
pub(crate) struct PreparedBatch {
    initial: LockSet<PinnedPolicy>,
    keys: Vec<DeliveryKey>,
    plans: Vec<ConcretePreparedDelivery>,
    paid: Option<PreparedChange>,
    target: instances::GoalRow,
    bonus_progress: u64,
    bonus_id: String,
    omega_required: bool,
}
impl PreparedBatch {
    pub(crate) async fn prelock(&self, tx: &Transaction<'_>) -> Result<(), ApplyError> { self.initial.prelock(tx).await.map_err(apply_error) }
    pub(crate) fn keys(&self) -> &[DeliveryKey] { &self.keys }
    pub(crate) fn plans(&self) -> impl Iterator<Item = &dyn PreparedDelivery> { self.plans.iter().map(|p| p as &dyn PreparedDelivery) }
    pub(crate) fn paid(&self) -> Option<&PreparedChange> { self.paid.as_ref() }
    pub(crate) fn target(&self) -> &instances::GoalRow { &self.target }
    pub(crate) fn bonus_progress(&self) -> u64 { self.bonus_progress }
    pub(crate) fn bonus_id(&self) -> &str { &self.bonus_id }
    pub(crate) fn omega_required(&self) -> bool { self.omega_required }
}

/// Validate existing and eligible missing periods before creating any of them.
async fn preflight(resources: &Resources, owner: i64, bounds: &BTreeMap<(String, i64), i64>) -> Result<(), BatchError> {
    let mut history = activation::load(resources);
    business::preflight(&resources.db, owner, bounds, |kind, start, end| Ok(activation::resolve(resources, &mut history, kind, start, end)?.is_some())).await.map_err(|error| match error { domain::ApplyError::Reprepare => BatchError::Reprepare, domain::ApplyError::Domain(error) => BatchError::Domain(error) })
}

pub(crate) async fn prepare(resources: &Resources, user: i64, owner: i64, id: &str, at: i64) -> Result<PreparedBatch, BatchError> {
    let current = business::target(&resources.db, owner, id, at).await?;
    let keys = journal::pending_for_character(&resources.db, super::CONSUMER_KEY, owner, (MAX_PAYMENT_PENDING_DELIVERIES + 1) as i64, resources.db.progress_registry().enabled_keys()).await?;
    if keys.len() > MAX_PAYMENT_PENDING_DELIVERIES { return Err(Error::Forbidden.into()); }
    let mut pending = Vec::with_capacity(keys.len());
    let mut bounds = BTreeMap::new();
    bounds.insert(("day".to_owned(), current.day_start), current.day_end);
    bounds.insert(("month".to_owned(), current.month_start), current.month_end);
    let mut history = activation::load(resources);
    let mut eligible_days = BTreeMap::new();
    for key in &keys {
        let event = match journal::delivery(&resources.db, key).await? { DeliveryState::Pending(event) => event, DeliveryState::Applied => return Err(BatchError::Reprepare), DeliveryState::Terminal | DeliveryState::Missing => return Err(Error::Unavailable.into()) };
        let mut fact = source::map(&event, &resources.sde)?;
        if let Some(fact) = &mut fact {
            business::retain_fact(&resources.db, owner, fact, &mut bounds, &mut eligible_days, |start, end| Ok(activation::resolve(resources, &mut history, "day", start, end)?.is_some())).await?;
        }
        pending.push(Pending { key: key.clone(), event, fact, pairs: Vec::new() });
    }
    preflight(resources, owner, &bounds).await?;
    let mut by_period = business::current_periods(&resources.db, owner, &current).await?;
    let mut pins = HashMap::new();
    let mut cache = PeriodCache::default();
    for item in &mut pending {
        if let Some(fact) = &mut item.fact {
            item.pairs = domain::prepare::ensure_fact::<crate::space::World>(resources, user, fact, at, &mut cache, &mut by_period, &mut pins).await?;
        }
    }
    let mut state = prepare::load_state(resources, user, owner, by_period, pins, true).await?;
    let initial = LockSet::capture(owner, &state)?;
    let mut plans = Vec::with_capacity(pending.len());
    for item in &pending { plans.push(prepare::prepared(item.key.clone(), &item.event, owner, &mut state, item.fact.as_ref(), &item.pairs, at)?); }
    let business::PaidPlan { target, bonus_progress, bonus_id, omega_required, paid } = business::finish(&mut state, owner, id, &current, at)?;
    let paid = paid.map(PreparedChange);
    // Reject duplicate canonical keys rather than silently losing a receipt lock.
    if keys.iter().map(|k| &k.event_id).collect::<BTreeSet<_>>().len() != keys.len() { return Err(Error::Invalid.into()); }
    Ok(PreparedBatch { initial, keys, plans, paid, target, bonus_progress, bonus_id, omega_required })
}
