//! The project adapter for the shared prepared receipt lifecycle.
//! Lua and complete source/candidate snapshots are prepared before admission.
//! Both natural drain and inline terminal catch-up use this same prelock/apply
//! implementation; only the shared driver's claim mode differs.
use std::{future::Future, pin::Pin, sync::Arc};
use infinity_storage::{dao::{corporations::registry, lua_content::activations, projects}, transaction::TxFuture};
use crate::{db::{Transaction, outbox::Outbox}, progress::{ApplyError, ContentProgressResources, DeliveryKey, EventEnvelope, PrepareOutcome, PreparedDelivery}, dao::progress::{self as journal, DeliveryState}};
use super::{prepare::{PreparedSource, VirtualState}, super::{Error, Resources, NAMESPACE, rewards}};

pub(super) fn apply_error(error: Error) -> ApplyError {
    match error { Error::Conflict => ApplyError::Reprepare, other => ApplyError::Call(other.into()) }
}
pub(super) struct Delivery {
    pub key: DeliveryKey,
    pub event: EventEnvelope,
    pub prepared: PreparedSource,
}
impl Delivery {
    fn same_source(&self, event: &EventEnvelope) -> bool {
        self.event.event == event.event && self.event.source_key == event.source_key
            && self.event.source_namespace == event.source_namespace && self.event.schema_version == event.schema_version
            && self.event.occurred_at == event.occurred_at && self.event.subject_character_id == event.subject_character_id
            && self.event.origin == event.origin && self.event.ordinal == event.ordinal
            && self.event.kind == event.kind && self.event.causation == event.causation
            && serde_json::from_str::<serde_json::Value>(&self.event.context).ok() == serde_json::from_str::<serde_json::Value>(&event.context).ok()
    }
    pub(super) async fn prepare(resources: &Resources, key: DeliveryKey, event: EventEnvelope, state: &mut VirtualState) -> Result<Self, Error> {
        let prepared = PreparedSource::prepare(resources, &event, state).await?;
        Ok(Self { key, event, prepared })
    }
    /// A mining source is prepared semantically before its journal UUID exists.
    /// Binding may change only journal-assigned identity/time, never source data.
    pub(super) fn bind(&self, event: EventEnvelope) -> Result<Binding<'_>, Error> {
        if !self.same_source(&event) { return Err(Error::Conflict); }
        Ok(Binding { source: self, key: DeliveryKey { consumer_key: self.key.consumer_key.clone(), event_id: event.event_id.clone() }, event })
    }
    pub(super) fn ids(&self) -> impl Iterator<Item = &String> { self.prepared.candidates.iter().map(|candidate| &candidate.row.id) }
    pub(super) fn actor(&self) -> Option<i64> { self.prepared.facts.first().map(|fact| fact.actor) }
    pub(super) fn actors(&self) -> Vec<i64> {
        let mut actors: Vec<_> = self.event.subject_character_id.into_iter()
            .chain(self.prepared.candidates.iter().flat_map(|candidate| candidate.intervals.iter().map(|interval| interval.character_id))).collect();
        actors.sort_unstable(); actors.dedup(); actors
    }
    pub(super) fn corporations(&self) -> Vec<i64> {
        let mut corporations: Vec<_> = super::event_corporation(&self.event.event).into_iter()
            .chain(self.prepared.candidates.iter().map(|candidate| candidate.row.corporation_id)).collect();
        corporations.sort_unstable(); corporations.dedup(); corporations
    }
    pub(super) fn namespaces(&self) -> Vec<&str> {
        let mut namespaces: Vec<_> = self.prepared.candidates.iter().map(|candidate| candidate.row.namespace.as_str()).collect();
        namespaces.sort_unstable(); namespaces.dedup(); namespaces
    }
    pub(super) async fn revalidate(&self, tx: &Transaction<'_>) -> Result<(), Error> {
        let Some(actor) = self.actor() else { return Ok(()); };
        let current = PreparedSource::rows(tx, self.prepared.corporation, actor).await?;
        if current.len() != self.prepared.candidates.len() || current.iter().zip(&self.prepared.candidates).any(|(row, candidate)| *row != candidate.row) { return Err(Error::Conflict); }
        if registry::current_tenure(tx, actor).await? != self.prepared.tenure { return Err(Error::Conflict); }
        for candidate in &self.prepared.candidates {
            if projects::participants::get(tx, &candidate.row.id, actor).await? != candidate.participant { return Err(Error::Conflict); }
            if projects::freelance::intervals(tx, std::slice::from_ref(&candidate.row.id)).await? != candidate.intervals { return Err(Error::Conflict); }
        }
        Ok(())
    }
}
impl PreparedDelivery for Delivery {
    fn key(&self) -> &DeliveryKey { &self.key }
    fn prelock<'a, 'tx>(&'a self, tx: &'a Transaction<'tx>) -> TxFuture<'a, (), ApplyError> {
        Box::pin(async move {
            let mut namespaces = self.namespaces();
            namespaces.push(NAMESPACE); namespaces.sort_unstable(); namespaces.dedup();
            for namespace in namespaces { activations::lock_namespace(tx, namespace, false).await?; }
            let corporations = self.corporations();
            let characters = self.actors();
            projects::admission::source(tx, &corporations, &characters).await?;
            if !registry::lock_admission(tx, &[], &corporations, &characters).await? { return Err(ApplyError::Reprepare); }
            let ids: Vec<_> = self.ids().cloned().collect();
            projects::instances::lock_sorted(tx, &ids).await?;
            self.revalidate(tx).await.map_err(apply_error)
        })
    }
    fn apply<'a, 'tx>(&'a self, tx: &'a Transaction<'tx>, outbox: &'a mut Outbox, _sde: &'a infinity_sde::Sde, event: &'a EventEnvelope) -> TxFuture<'a, (), ApplyError> {
        Box::pin(async move {
            if !self.same_source(event) { return Err(ApplyError::Reprepare); }
            let Some(actor) = self.prepared.facts.first().map(|fact| fact.actor) else { return Ok(()); };
            for candidate in &self.prepared.candidates {
                if !candidate.changed { continue; }
                let at = candidate.applied_at.ok_or_else(|| apply_error(Error::Invalid))?;
                rewards::accept_in(tx, outbox, &candidate.row, actor, candidate.progress, &candidate.remainder, &event.event_id, at).await.map_err(apply_error)?;
            }
            Ok(())
        })
    }
}
pub(super) fn prepare(resources: ContentProgressResources, key: DeliveryKey) -> Pin<Box<dyn Future<Output = Result<PrepareOutcome, ApplyError>> + Send>> {
    Box::pin(async move {
        let event = match journal::delivery(&resources.db, &key).await? {
            DeliveryState::Applied => return Ok(PrepareOutcome::AlreadyApplied),
            DeliveryState::Terminal => return Err(ApplyError::Terminal),
            DeliveryState::Missing => return Err(apply_error(Error::Unavailable)),
            DeliveryState::Pending(event) => event,
        };
        let resources = Resources { db: resources.db, world: resources.world, sde: resources.sde, policies: resources.policies, config: infinity_config::game().projects.clone(), request_policy: None };
        let plan = Delivery::prepare(&resources, key, event, &mut VirtualState::default()).await.map_err(apply_error)?;
        Ok(PrepareOutcome::Ready(Arc::new(plan)))
    })
}

pub(super) struct Binding<'a> { source: &'a Delivery, pub key: DeliveryKey, event: EventEnvelope }
impl PreparedDelivery for Binding<'_> {
    fn key(&self) -> &DeliveryKey { &self.key }
    fn prelock<'a, 'tx>(&'a self, tx: &'a Transaction<'tx>) -> TxFuture<'a, (), ApplyError> { self.source.prelock(tx) }
    fn apply<'a, 'tx>(&'a self, tx: &'a Transaction<'tx>, outbox: &'a mut Outbox, sde: &'a infinity_sde::Sde, event: &'a EventEnvelope) -> TxFuture<'a, (), ApplyError> {
        Box::pin(async move {
            if self.event != *event { return Err(ApplyError::Reprepare); }
            self.source.apply(tx, outbox, sde, event).await
        })
    }
}
