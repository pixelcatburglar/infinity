//! Complete terminal catch-up over immutable corporation/participant sources.
//! Preparation flushes actors outside every lock and retains all policy nonmatches.
//! Transactions take complete namespace, combined source, canonical registry and
//! project unions before known receipts; all scope drift requires outside reprepare.
use std::collections::BTreeSet;
use infinity_storage::dao::{projects::{self, ProjectRow}, corporations::registry, lua_content::activations};
use crate::{dao::{progress::{self as journal, DeliveryState}, mining_ledger::progress as ledger}, db::{Transaction, outbox::Outbox}, progress::{self, DeliveryKey, EventEnvelope, PreparedDelivery, ClaimMode, ApplyOutcome, ApplyError}};
use super::{CONSUMER, delivery::Delivery, mining::PreparedMining, prepare::VirtualState, source, super::{Error, Resources, NAMESPACE}};

pub(crate) struct Batch {
    pub corporation: i64,
    initial: Vec<ProjectRow>,
    keys: Vec<DeliveryKey>,
    plans: Vec<Delivery>,
    mining: PreparedMining,
    mined: Vec<Delivery>,
    actors: Vec<i64>,
    intervals: Vec<projects::freelance::Interval>,
    dependencies: Vec<ProjectRow>,
    scope_ids: Vec<String>,
}
fn apply_error(error: ApplyError) -> Error {
    match error { ApplyError::Reprepare => Error::Conflict, ApplyError::Terminal => Error::Unavailable, other => Error::Internal(other.into_call()) }
}
impl Batch {
    pub(crate) async fn source_actors(resources: &Resources, corporation: i64) -> Result<Vec<i64>, Error> {
        let rows = projects::instances::candidates(&resources.db, corporation).await?;
        let ids: Vec<_> = rows.iter().map(|row| row.id.clone()).collect();
        let mut actors: Vec<_> = projects::freelance::intervals(&resources.db, &ids).await?.iter().map(|interval| interval.character_id).collect();
        actors.sort_unstable(); actors.dedup(); Ok(actors)
    }
    pub(crate) async fn prepare(resources: &Resources, corporation: i64) -> Result<Self, Error> {
        Self::prepare_with_extra(resources, corporation, &[]).await
    }
    pub(crate) async fn prepare_with_extra(resources: &Resources, corporation: i64, extra_ids: &[String]) -> Result<Self, Error> {
        let mut actors = Self::source_actors(resources, corporation).await?;
        actors.extend(projects::freelance::intervals(&resources.db, extra_ids).await?.iter().map(|interval| interval.character_id));
        actors.sort_unstable(); actors.dedup();
        resources.world.flush_project_sources(&[corporation], &actors).await?;
        let initial = projects::instances::candidates(&resources.db, corporation).await?;
        let mut ids: Vec<_> = initial.iter().map(|row| row.id.clone()).chain(extra_ids.iter().cloned()).collect();
        ids.sort_unstable(); ids.dedup();
        let mut extra = Vec::new();
        for id in extra_ids {
            extra.push(projects::instances::get(&resources.db, id).await?.ok_or(Error::Conflict)?);
        }
        let intervals = projects::freelance::intervals(&resources.db, &ids).await?;
        let mut current_actors: Vec<_> = intervals.iter().map(|interval| interval.character_id).collect();
        current_actors.sort_unstable(); current_actors.dedup();
        if current_actors != actors { return Err(Error::Conflict); }
        let keys = journal::projects::pending_for_corporation(&resources.db, CONSUMER, corporation, &actors).await?;
        let mut state = VirtualState::default();
        let mut plans = Vec::with_capacity(keys.len());
        for key in &keys {
            let event = match journal::delivery(&resources.db, key).await? {
                DeliveryState::Pending(event) => event,
                DeliveryState::Applied => return Err(Error::Conflict),
                DeliveryState::Missing | DeliveryState::Terminal => return Err(Error::Unavailable),
            };
            plans.push(Delivery::prepare(resources, key.clone(), event, &mut state).await?);
        }
        let mining = PreparedMining::prepare(&resources.db, corporation, &actors).await?;
        let mut mined = Vec::new();
        for (ordinal, (key, event)) in mining.events.iter().enumerate() {
            if !source::KINDS.contains(&event.kind()) { continue; }
            let (occurred_at, context) = event.resource_metadata().ok_or(Error::Invalid)?;
            let envelope = EventEnvelope {
                event_id: String::new(), event: event.clone(), schema_version: progress::codec::SCHEMA_VERSION,
                kind: event.kind().into(), payload: progress::codec::encode(event)?, occurred_at, recorded_at: 0,
                source_namespace: "business".into(), source_key: key.as_str().into(), ordinal: i64::try_from(ordinal).map_err(|_| Error::Invalid)?,
                context: serde_json::to_string(context).map_err(|error| Error::from(anyhow::Error::from(error)))?,
                causation: None, origin: context.origin.as_str().into(), subject_character_id: super::event_actor(event),
            };
            let delivery = DeliveryKey { consumer_key: CONSUMER.into(), event_id: String::new() };
            mined.push(Delivery::prepare(resources, delivery, envelope, &mut state).await?);
        }
        let mut dependencies = std::collections::BTreeMap::new();
        for row in initial.iter().chain(&extra) { dependencies.insert(row.id.clone(), row.clone()); }
        for candidate in plans.iter().chain(&mined).flat_map(|plan| &plan.prepared.candidates) {
            dependencies.entry(candidate.row.id.clone()).or_insert_with(|| candidate.row.clone());
        }
        Ok(Self { corporation, initial, keys, plans, mining, mined, actors, intervals, dependencies: dependencies.into_values().collect(), scope_ids: ids })
    }
    pub(crate) fn ids(&self) -> impl Iterator<Item = &String> { self.initial.iter().map(|row| &row.id) }
    pub(crate) async fn prelock(&self, tx: &Transaction<'_>, extra_ids: &[String], characters: &[i64]) -> Result<(), Error> {
        let mut namespaces: Vec<_> = self.dependencies.iter().map(|row| row.namespace.as_str()).chain(std::iter::once(NAMESPACE)).collect();
        namespaces.sort_unstable(); namespaces.dedup();
        for namespace in namespaces { activations::lock_namespace(tx, namespace, false).await?; }
        let mut corporations = vec![self.corporation];
        corporations.extend(self.dependencies.iter().map(|row| row.corporation_id));
        corporations.extend(self.plans.iter().chain(&self.mined).flat_map(Delivery::corporations));
        corporations.extend(self.mining.rows.iter().filter_map(|row| row.corporation_id));
        corporations.sort_unstable(); corporations.dedup();
        let mut actors = self.actors.clone();
        actors.extend_from_slice(characters);
        actors.extend(self.plans.iter().chain(&self.mined).flat_map(Delivery::actors));
        actors.extend(self.mining.rows.iter().map(|row| row.character_id));
        actors.sort_unstable(); actors.dedup();
        projects::admission::terminal(tx, &corporations, &actors).await?;
        if !registry::lock_admission(tx, &[], &corporations, &actors).await? { return Err(Error::Conflict); }
        if extra_ids.iter().any(|id| self.dependencies.iter().all(|row| row.id != *id)) { return Err(Error::Conflict); }
        let mut ids: Vec<_> = self.dependencies.iter().map(|row| row.id.clone()).collect();
        ids.sort_unstable(); ids.dedup();
        projects::instances::lock_sorted(tx, &ids).await?;
        if projects::instances::candidates(tx, self.corporation).await? != self.initial { return Err(Error::Conflict); }
        if projects::freelance::intervals(tx, &self.scope_ids).await? != self.intervals { return Err(Error::Conflict); }
        for row in &self.dependencies {
            if projects::instances::get(tx, &row.id).await?.as_ref() != Some(row) { return Err(Error::Conflict); }
        }
        let mut checked_actors = BTreeSet::new();
        let mut checked_participants = BTreeSet::new();
        for plan in self.plans.iter().chain(&self.mined) {
            let Some(actor) = plan.actor() else { continue; };
            if checked_actors.insert(actor) && registry::current_tenure(tx, actor).await? != plan.prepared.tenure { return Err(Error::Conflict); }
            let rows = super::prepare::PreparedSource::rows(tx, plan.prepared.corporation, actor).await?;
            if rows.iter().map(|row| &row.id).ne(plan.prepared.candidate_ids.iter()) { return Err(Error::Conflict); }
            for candidate in &plan.prepared.candidates {
                if checked_participants.insert((candidate.row.id.as_str(), actor))
                    && projects::participants::get(tx, &candidate.row.id, actor).await? != candidate.participant { return Err(Error::Conflict); }
                if projects::freelance::intervals(tx, std::slice::from_ref(&candidate.row.id)).await? != candidate.intervals { return Err(Error::Conflict); }
            }
        }
        if journal::projects::pending_for_corporation(tx, CONSUMER, self.corporation, &self.actors).await? != self.keys { return Err(Error::Conflict); }
        if ledger::lock_pending_for_corporation(tx, self.corporation, &self.actors).await? != self.mining.rows { return Err(Error::Conflict); }
        Ok(())
    }
    pub(crate) async fn apply(&self, tx: &Transaction<'_>, outbox: &mut Outbox, resources: &Resources) -> Result<(), Error> {
        // Use the existing preparation/journal path once, before binding real UUIDs.
        // ClaimedEvent is the same post-commit publication path used by crime facts.
        let mut child: Outbox = Outbox::default();
        for (key, event) in &self.mining.events {
            child.event_from(crate::db::outbox::SourceKey::new(event.kind(), match event {
                crate::lua::events::GameEvent::OreMined { slices, .. } | crate::lua::events::GameEvent::GasHarvested { slices, .. } => slices.first().ok_or(Error::Invalid)?.log_id,
                _ => return Err(Error::Invalid),
            }), event.clone());
            let _ = key;
        }
        let inserted = progress::prepare_batch(&mut child, tx, 0, resources.db.progress_registry()).await?;
        for (key, event) in &self.mining.events { if inserted.contains(key.as_str()) { outbox.claimed_event(event.clone()); } }
        let ids: Vec<_> = self.mining.rows.iter().map(|row| row.log_id).collect();
        if !ids.is_empty() && ledger::mark_aggregated(tx, &ids).await? != ids.len() as u64 { return Err(Error::Conflict); }
        let mut bound = Vec::with_capacity(self.mined.len());
        for plan in &self.mined {
            let event = journal::source(tx, "business", &plan.event.source_key).await?.ok_or(Error::Unavailable)?;
            bound.push(plan.bind(event)?);
        }
        let mut keys = self.keys.clone(); keys.extend(bound.iter().map(|plan| plan.key.clone()));
        keys.sort_by(|a,b| (&a.consumer_key,&a.event_id).cmp(&(&b.consumer_key,&b.event_id)));
        keys.dedup();
        for key in &keys {
            match journal::lock_delivery(tx, key).await? {
                DeliveryState::Pending(_) => {}, DeliveryState::Applied => return Err(Error::Conflict),
                DeliveryState::Missing | DeliveryState::Terminal => return Err(Error::Unavailable),
            }
        }
        let registration = super::registration();
        for plan in self.plans.iter().map(|plan| plan as &dyn PreparedDelivery).chain(bound.iter().map(|plan| plan as &dyn PreparedDelivery)) {
            if !matches!(progress::apply_once_tx(tx, outbox, &resources.sde, &registration, plan.key().clone(), Some(plan), ClaimMode::Blocking).await.map_err(apply_error)?, ApplyOutcome::Applied) { return Err(Error::Conflict); }
        }
        Ok(())
    }
}
