//! Preparation of native daily-goal delivery plans.
//! Natural delivery admits its proven subject before goal locks so completion
//! facts share the project source fence. Paid catch-up keeps its economy ordering;
//! frozen goals, retained content and receipts use the existing shared driver.
use std::{collections::{BTreeMap, HashMap}, future::Future, pin::Pin, sync::Arc};
use {infinity_storage::dao::{characters::persistence, daily_goals::periods::PeriodRow}, crate::{dao::progress::{self as journal, DeliveryState}, db::outbox::Outbox, lua::content::PinnedPolicy, progress::{ApplyError, ContentProgressResources, DeliveryKey, EventEnvelope, PrepareOutcome, PreparedDelivery}}}; use infinity_storage::transaction::TxFuture; use infinity_service::call::CallError;
use infinity_sde::Sde;
use crate::db::Transaction;
use infinity_social::daily_goals::{policy, progress::{prepare::{self as business, PeriodCache}, state::VirtualState, Fact}};
use super::{source, effects::apply_error};
use super::super::{Error, Resources};

fn failure(error: Error) -> CallError {
    match error { Error::Internal(error) => error, other => CallError::Internal(anyhow::anyhow!("daily preparation: {other:?}")) }
}

struct Identity {
    event_id: String, schema_version: i32, kind: String, payload: String,
    occurred_at: i64, recorded_at: i64, namespace: String, source_key: String,
    ordinal: i64, context: String, causation: Option<String>, origin: String, subject: Option<i64>,
}
impl Identity {
    fn new(e: &EventEnvelope) -> Self { Self { event_id: e.event_id.clone(), schema_version: e.schema_version, kind: e.kind.clone(), payload: e.payload.clone(), occurred_at: e.occurred_at, recorded_at: e.recorded_at, namespace: e.source_namespace.clone(), source_key: e.source_key.clone(), ordinal: e.ordinal, context: e.context.clone(), causation: e.causation.clone(), origin: e.origin.clone(), subject: e.subject_character_id } }
    fn matches(&self, e: &EventEnvelope) -> bool { self.event_id == e.event_id && self.schema_version == e.schema_version && self.kind == e.kind && self.payload == e.payload && self.occurred_at == e.occurred_at && self.recorded_at == e.recorded_at && self.namespace == e.source_namespace && self.source_key == e.source_key && self.ordinal == e.ordinal && self.context == e.context && self.causation == e.causation && self.origin == e.origin && self.subject == e.subject_character_id }
}

/// A delivery owns only the canonical identity and its prepared state, never World.
pub(crate) struct ConcretePreparedDelivery { key: DeliveryKey, identity: Identity, change: Option<PreparedChange>, source_actor: Option<i64> }
impl PreparedDelivery for ConcretePreparedDelivery {
    fn key(&self) -> &DeliveryKey { &self.key }
    fn prelock<'a, 'tx>(&'a self, tx: &'a Transaction<'tx>) -> TxFuture<'a, (), ApplyError> {
        Box::pin(async move {
            if let Some(change) = &self.change {
                if let Some(actor) = self.source_actor {
                    infinity_storage::dao::projects::admission::source(tx, &[], &[actor]).await?;
                }
                change.prelock(tx).await?;
            }
            Ok(())
        })
    }
    fn apply<'a, 'tx>(&'a self, tx: &'a Transaction<'tx>, outbox: &'a mut Outbox, _sde: &'a Sde, event: &'a EventEnvelope) -> TxFuture<'a, (), ApplyError> {
        Box::pin(async move {
            if !self.identity.matches(event) { return Err(ApplyError::Reprepare); }
            if let Some(change) = &self.change { change.apply(tx, outbox).await?; }
            Ok(())
        })
    }
}

/// A direct mutation prepared outside SQL locks.
pub(crate) struct PreparedChange(pub(in crate::services::daily_goals) business::PreparedChange<PinnedPolicy>);
impl PreparedChange {
    pub(crate) async fn prelock(&self, tx: &Transaction<'_>) -> Result<(), ApplyError> { self.0.prelock(tx).await.map_err(apply_error) }
    pub(crate) async fn apply(&self, tx: &Transaction<'_>, outbox: &mut Outbox) -> Result<(), ApplyError> { self.0.apply(tx, outbox).await.map_err(apply_error) }
}

pub(super) async fn load_state(resources: &Resources, user: i64, character: i64, periods: BTreeMap<(String, i64), PeriodRow>, pins: HashMap<(String, String), PinnedPolicy>, bounded: bool) -> Result<VirtualState<PinnedPolicy>, Error> {
    business::load_state(&policy::Resources { db: &resources.db, policies: &resources.policies }, user, character, periods, pins, bounded).await
}


/// Capture this stage immediately before simulating the next canonical receipt.
pub(super) fn prepared(key: DeliveryKey, event: &EventEnvelope, owner: i64, state: &mut VirtualState<PinnedPolicy>, fact: Option<&Fact>, pairs: &[(i64, i64)], at: i64) -> Result<ConcretePreparedDelivery, Error> {
    let change = business::prepared_fact(owner, state, fact, pairs, at)?;
    Ok(ConcretePreparedDelivery { key, identity: Identity::new(event), change: Some(PreparedChange(change)), source_actor: None })
}

/// Prepare a canonical receipt before entering the shared driver's transaction.
pub(crate) fn delivery(resources: ContentProgressResources, key: DeliveryKey) -> Pin<Box<dyn Future<Output = Result<PrepareOutcome, ApplyError>> + Send>> {
    Box::pin(async move {
        let event = match journal::delivery(&resources.db, &key).await? {
            DeliveryState::Applied => return Ok(PrepareOutcome::AlreadyApplied),
            DeliveryState::Terminal => return Err(ApplyError::Terminal),
            DeliveryState::Missing => return Err(CallError::Internal(anyhow::anyhow!("daily delivery missing")).into()),
            DeliveryState::Pending(event) => event,
        };
        let identity = Identity::new(&event);
        // A deployment stop acknowledges source receipts without awarding progress;
        // replaying stopped-period gameplay on release would mint unearned catch-up.
        if !infinity_config::game().daily_goals.enabled {
            return Ok(PrepareOutcome::Ready(Arc::new(ConcretePreparedDelivery { key, identity, change: None, source_actor: None })));
        }
        let mut fact = source::map(&event, &resources.sde).map_err(ApplyError::Permanent)?;
        let daily = Resources { db: resources.db, world: resources.world, sde: resources.sde, policies: resources.policies, config: infinity_config::game().daily_goals.clone() };
        if let Some(fact) = fact.as_mut() {
            if let Some(user) = persistence::user_for_character(&daily.db, fact.character).await? {
                let at = infinity_core::time::filetime_now();
                let mut periods = BTreeMap::new(); let mut pins = HashMap::new();
                let pairs = business::ensure_fact::<crate::space::World>(&daily, user, fact, at, &mut PeriodCache::default(), &mut periods, &mut pins).await.map_err(failure)?;
                if !pairs.is_empty() {
                    let mut state = load_state(&daily, user, fact.character, periods, pins, false).await.map_err(failure)?;
                    if event.subject_character_id != Some(fact.character) { return Err(ApplyError::Reprepare); }
                    let mut plan = prepared(key, &event, fact.character, &mut state, Some(fact), &pairs, at).map_err(failure)?;
                    plan.source_actor = Some(fact.character);
                    return Ok(PrepareOutcome::Ready(Arc::new(plan)));
                }
            }
        }
        Ok(PrepareOutcome::Ready(Arc::new(ConcretePreparedDelivery { key, identity, change: None, source_actor: None })))
    })
}


#[cfg(all(test, feature = "tests-content"))] mod tests;
