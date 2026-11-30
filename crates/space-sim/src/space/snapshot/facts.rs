//! Frozen combat facts and corresponding persistent condition checkpoints.
//! Server-side actor snapshots have no client protocol or independent timer.
//! Pending batches retain their original identities across transaction retries.
use super::*;
use {infinity_storage::Executor, crate::db::outbox::{Outbox, SourceKey}};
use crate::space::combat_facts::{CapturedFacts, Refusal};

pub(crate) struct FactCheckpoint {
    batches: Vec<Arc<CapturedFacts>>,
    conditions: Vec<combat::squadron::DirtyConditionCapture>,
}

pub(crate) fn capture_fact_checkpoint(s: &mut System) -> std::result::Result<Option<Arc<FactCheckpoint>>, Refusal> {
    prepare_fact_checkpoint(s).map(|(frame, _)| frame)
}

pub(super) fn prepare_fact_checkpoint(s: &mut System) -> std::result::Result<(Option<Arc<FactCheckpoint>>, i64), Refusal> {
    let at = prepare_fact_checkpoint_sources(s)?;
    Ok((capture_fact_checkpoint_at(s, at)?, at))
}

/// Close source lifetimes before a boundary captures its final fitted state.
pub(in crate::space) fn prepare_fact_checkpoint_sources(s: &mut System) -> std::result::Result<i64, Refusal> {
    s.observe_combat_utc()?;
    s.checkpoint_combat_scrambles()?;
    Ok(s.combat_observed_time())
}

pub(in crate::space) fn capture_fact_checkpoint_at(s: &mut System, at: i64) -> std::result::Result<Option<Arc<FactCheckpoint>>, Refusal> {
    let Some(facts) = s.combat_facts.as_mut() else { return Ok(None) };
    match facts.capture(at) {
        Ok(_) => {},
        Err(Refusal::Full) if facts.batch_count() != 0 => {},
        Err(error) => return Err(error),
    }
    let batches = facts.pending_batches();
    if batches.is_empty() { return Ok(None); }
    let conditions = s.persistent_balls().filter_map(|ball| s.capture_dirty_condition(ball.id, true, at)).collect();
    Ok(Some(Arc::new(FactCheckpoint { batches, conditions })))
}

impl FactCheckpoint {
    pub(crate) fn events(&self) -> impl Iterator<Item = crate::space::combat_facts::CapturedEvent> + '_ {
        self.batches.iter().flat_map(|batch| batch.events())
    }

    pub(crate) fn append<E>(&self, outbox: &mut Outbox<E>) {
        for captured in self.events() {
            let key = SourceKey::canonical(captured.event.kind(), captured.identity, captured.ordinal);
            outbox.event_from(key, captured.event);
        }
    }

    pub(crate) fn captures(&self) -> Vec<combat::squadron::DirtyConditionCapture> { self.conditions.clone() }
    pub(crate) fn condition_rows(&self) -> impl Iterator<Item = (i64, [f64; 3], i64)> + '_ {
        self.conditions.iter().filter_map(|capture| capture.single().map(|c| (c.item_id, [c.shield, c.armor_damage, c.hull_damage], c.sampled_at)))
    }
    /// Cold reconciliation acknowledges only captured HP and member resources
    /// whose durable identity, revisions and slot fences still prove the tuple.
    pub(crate) async fn verified_checkpoint(&self, ex: &crate::db::Transaction<'_>) -> std::result::Result<combat::squadron::CommittedCheckpoint, infinity_storage::Error> {
        let mut roots: Vec<_> = self.conditions.iter().filter_map(|capture|
            capture.single().map(|row| row.item_id).or_else(|| capture.squadron().map(|row| row.item_id))).collect();
        roots.sort_unstable();
        roots.dedup();
        for item in roots { infinity_storage::dao::items::ship::lock_reload_ship(ex, item).await?; }
        let mut squadron_ids: Vec<_> = self.conditions.iter().filter_map(|capture| capture.squadron().map(|row| row.item_id)).collect();
        squadron_ids.sort_unstable();
        squadron_ids.dedup();
        if !squadron_ids.is_empty() { infinity_storage::dao::items::fighters::lock_bindings(ex, &squadron_ids, None).await?; }
        let ids: Vec<_> = self.conditions.iter().filter_map(|capture| capture.single().map(|c| c.item_id)).collect();
        let mut rows = if ids.is_empty() { Vec::new() } else { infinity_storage::dao::items::dogma::overrides_for(ex, &ids).await? };
        rows.sort_unstable_by_key(|row| (row.item_id, row.attribute_id));
        let attrs = [infinity_core::consts::dogma::ATTR_SHIELD_CHARGE, infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE, infinity_core::consts::dogma::ATTR_HULL_DAMAGE];
        let singles = self.conditions.iter().filter_map(|capture| {
            let condition = capture.single()?;
            let values = [condition.shield, condition.armor_damage, condition.hull_damage];
            attrs.iter().enumerate().all(|(i, attribute)| {
                rows.binary_search_by_key(&(condition.item_id, *attribute), |row| (row.item_id, row.attribute_id))
                    .ok().is_some_and(|index| {
                        let row = &rows[index];
                        row.value == values[i] && row.updated_at == if i == 0 { condition.sampled_at } else { 0 }
                    })
            }).then_some(condition.item_id)
        }).collect();
        let mut saves = Vec::new();
        let mut squadrons: Vec<_> = self.conditions.iter().filter_map(|capture| capture.squadron()).collect();
        squadrons.sort_by_key(|capture| capture.item_id);
        for squadron in squadrons {
            let Some(generation) = squadron.members.first().map(|row| row.roster_generation) else { continue };
            if squadron.members.iter().any(|row| row.roster_generation != generation) { continue; }
            let Some(header) = infinity_storage::dao::fighters::read(ex, squadron.item_id).await? else { continue };
            if header.roster_generation != generation || header.control_epoch < squadron.entry.control_epoch
                || header.revision < squadron.entry.squadron_revision { continue; }
            match &squadron.entry.source {
                combat::squadron::EntrySource::Persisted(identity) => {
                    if header.item_id != identity.item || header.content_namespace != identity.content_namespace
                        || header.content_version != identity.content_version { continue; }
                }
                #[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-slash", feature = "tests-space")))]
                combat::squadron::EntrySource::Synthetic => {}
            }
            let stored = infinity_storage::dao::fighters::members::lock_roster(ex, squadron.item_id, generation).await?;
            let fences = infinity_storage::dao::fighters::abilities::lock_fences(ex, squadron.item_id).await?;
            let states = infinity_storage::dao::fighters::abilities::member_states(ex, squadron.item_id, generation).await?;
            if fences.len() != squadron.entry.slots.len() || squadron.entry.slots.iter().enumerate().any(|(position, definition)| {
                if squadron.entry.slots[..position].iter().any(|other| other.slot == definition.slot) { return true; }
                let Ok(index) = usize::try_from(definition.slot) else { return true };
                index >= squadron.entry.fences.len() || !fences.iter().any(|fence|
                    fence.slot == definition.slot && Some((fence.incarnation, fence.revision)) == squadron.entry.fences[index])
            }) { continue; }
            let mut saved = Vec::new();
            for member in &squadron.members {
                let Some(next) = member.expected_revision.checked_add(1) else { continue };
                if infinity_storage::dao::fighters::losses::settled(ex, squadron.item_id, member.roster_generation, member.incarnation).await? { continue; }
                let Some(row) = stored.iter().find(|row| row.ordinal == i32::from(member.ordinal)
                    && row.member_incarnation == member.incarnation && row.shield == member.shield
                    && row.checkpoint_revision == next) else { continue };
                if member.slots.iter().enumerate().any(|(index, resource)| {
                    let definition = squadron.entry.slots.iter().find(|definition| usize::try_from(definition.slot).ok() == Some(index));
                    match (definition, resource) {
                        (None, None) => false,
                        (Some(definition), Some(resource)) => {
                            crate::space::fighters::resources::project_slot(definition, std::iter::once(resource), 0).is_err()
                                || states.iter().filter(|state| state.member_incarnation == member.incarnation
                                    && state.slot == definition.slot && state.remaining == resource.remaining
                                    && state.cooldown_start == resource.cooldown.map(|value| value.started_at)
                                    && state.cooldown_end == resource.cooldown.map(|value| value.ends_at)).count() != 1
                        }
                        _ => true,
                    }
                }) || states.iter().filter(|state| state.member_incarnation == member.incarnation).count() != squadron.entry.slots.len() { continue; }
                saved.push(combat::squadron::SavedMember {
                    roster_generation: member.roster_generation, ordinal: member.ordinal, incarnation: member.incarnation,
                    expected_revision: member.expected_revision, revision: row.checkpoint_revision, shield: member.shield, slots: member.slots,
                });
            }
            if saved.is_empty() { continue; }
            saves.push(combat::squadron::SquadronSave {
                item_id: squadron.item_id, generation: squadron.generation, revision: squadron.revision, sampled_at: squadron.sampled_at,
                complete: saved.len() == squadron.members.len(), saved,
            });
        }
        Ok(combat::squadron::CommittedCheckpoint { singles, saves })
    }


    /// Absence is not proof of rollback until the caller reacquires its domain row locks.
    pub(crate) async fn is_committed(&self, ex: &(impl Executor + ?Sized)) -> std::result::Result<bool, infinity_storage::Error> {
        let mut complete = true;
        for captured in self.events() {
            let key = SourceKey::canonical(captured.event.kind(), captured.identity, captured.ordinal);
            let Some(stored) = crate::dao::progress::source(ex, "business", key.as_str()).await? else {
                complete = false;
                continue;
            };
            let (occurred_at, context) = crate::lua::events::combat::metadata(&captured.event)
                .ok_or_else(|| infinity_storage::Error::Progress(anyhow::anyhow!("combat fact missing metadata")))?;
            let expected_context = serde_json::to_value(context).map_err(|e| infinity_storage::Error::Progress(e.into()))?;
            let actual_context: serde_json::Value = serde_json::from_str(&stored.context).map_err(|e| infinity_storage::Error::Progress(e.into()))?;
            if stored.event != captured.event || stored.occurred_at != occurred_at || actual_context != expected_context
                || stored.origin != context.origin.as_str() || stored.ordinal != captured.ordinal
                || stored.subject_character_id != crate::lua::events::combat::subject(&captured.event) {
                return Err(infinity_storage::Error::Progress(anyhow::anyhow!("combat source collision: {}", key.as_str())));
            }
        }
        Ok(complete)
    }

    pub(crate) fn acknowledge(&self, s: &mut System, written: &combat::squadron::CommittedCheckpoint) {
        for capture in &self.conditions {
            if let Some(condition) = capture.single() {
                if written.singles.contains(&condition.item_id) {
                    s.acknowledge_condition(condition.item_id, condition.generation, condition.revision);
                }
            }
        }
        for save in &written.saves {
            s.acknowledge_squadron_save(save.item_id, save.generation, save.revision, &save.saved, save.complete);
        }
        if let Some(facts) = s.combat_facts.as_mut() {
            for batch in &self.batches { facts.ack(batch); }
        }
    }

}

#[cfg(all(test, any(feature = "tests-effects", feature = "tests-space")))] mod tests;
#[cfg(all(test, feature = "tests-effects"))] pub(crate) use tests::facts_test_init;
