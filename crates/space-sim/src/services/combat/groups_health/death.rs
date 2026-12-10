//! Durable NPC death journal, fenced by the actor's existing dying transition.
//! Temporary NPCs have no persistent domain row; their journal source is the tombstone.
//! Activity NPCs additionally commit their stable member death, terminal activity,
//! den economy and frozen durable wreck in that same transaction. Ordinary bounty
//! processing remains outside the authoritative death transaction.
//! The system snapshot gate covers death-context capture, checkpoint commit and actor
//! finalization, then releases before map statistics, bounty, wreck and loot processing.
//! Required exploration kills retain positive-damage contributors in that same
//! transaction, before actor destruction can run a site-clear callback.
use super::*;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use crate::db::outbox::SourceKey;
use crate::lua::events::GameEvent;
use infinity_core::binary_amount::BinaryAmount;
use crate::space::{combat::FirstLethalSnapshot, snapshot::FactCheckpoint};
use crate::runtime_watchdog;

pub(crate) struct NpcDeathContext {
    frame: Option<Arc<FactCheckpoint>>,
    event: GameEvent,
    ball: Ball,
    had_unknown_commit: AtomicBool,
    /// The ordinary wreck draw frozen once inside the first actor install;
    /// retries reuse the same draft and its at-most-once bound IDs.
    wreck: Option<super::wreck::PreparedNpcWreck>,
    abyssal: Option<infinity_storage::dao::abyssal::types::Object>,
}

struct DeathEffect { key: String, fresh: bool }
impl crate::progress::Prepare for DeathEffect {
    fn prepare<'a, 'tx>(&'a mut self, _: &'a crate::db::Transaction<'tx>, _: &'a mut crate::progress::PrepareCx) -> infinity_storage::transaction::TxFuture<'a, (), crate::progress::PrepareError> {
        Box::pin(async { Ok(()) })
    }
}
impl crate::progress::AfterCommit for DeathEffect {
    fn after_commit(&mut self, registry: &crate::progress::Registry, committed: &std::collections::HashSet<String>) -> crate::progress::AfterCommitHandle {
        self.fresh = committed.contains(&self.key);
        crate::progress::AfterCommitHandle::empty(registry)
    }
}

fn death_key(snapshot: &FirstLethalSnapshot) -> SourceKey {
    SourceKey::canonical("NpcDestroyed", format!("{:032x}/{}/{}", u128::from_be_bytes(snapshot.victim.incarnation), snapshot.item_id, snapshot.token), 0)
}


fn death_event(snapshot: &FirstLethalSnapshot, system: i64, bounty: f64) -> Result<GameEvent, CallError> {
    let killer = snapshot.source.facts.and_then(|source| source.controller_entity());
    let killer_id = killer.and_then(|entity| entity.character_id);
    Ok(GameEvent::NpcDestroyed { death_id: death_key(snapshot).as_str().to_owned(),
        spawn_generation: snapshot.generation, npc: snapshot.victim, system_id: system,
        killer_id, killer, occurred_at: snapshot.lethal_at,
        base_bounty: BinaryAmount::from_f64(bounty).map_err(CallError::Internal)?,
        static_version: None, context: snapshot.source.facts.map_or(snapshot.victim_context, |source| source.context) })
}

async fn release(world: &World, system: i64, snapshot: &FirstLethalSnapshot) {
    let (item, token, generation) = (snapshot.item_id, snapshot.token, snapshot.generation);
    world.with(system, move |s| { s.release_pending_combat(item, token, generation); }).await;
}

async fn finalize(world: &World, system: i64, snapshot: &FirstLethalSnapshot, context: &Arc<NpcDeathContext>, written: crate::space::combat::squadron::CommittedCheckpoint, persistent: Option<i64>,
    abyssal: Option<infinity_storage::dao::abyssal::types::Object>) -> Result<bool, CallError> {
    let (item, token, generation) = (snapshot.item_id, snapshot.token, snapshot.generation);
    let natural = snapshot.source.force_origin.is_none()
        && snapshot.source.facts.is_none_or(|source| source.context.origin == infinity_service::facts::FactOrigin::Natural);
    let context = context.clone();
    let removed = world.with(system, move |s| {
        if let Some(frame) = &context.frame { frame.acknowledge(s, &written); }
        if s.combat_phase(item) != Some(crate::space::combat::CombatPhase::Dying { token })
            || s.combat_membership_generation(item) != Some(generation) { return false; }
        if natural { crate::services::exploration::dungeons::npc_killed(item); }
        if let Some(object) = abyssal { crate::space::abyssal::accepted_death(s, object); }
        s.destroy_ball(item);
        s.finalize_dying(item, token, generation);
        // The same actor turn that retires the NPC installs its frozen wreck;
        // a repeated finalize never re-publishes.
        if persistent.is_none() {
            if let Some(prepared) = &context.wreck { s.install_npc_wreck(prepared); }
        }
        true
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("NPC death actor unavailable")))?;
    if removed { forget_target(world, item); }
    if let Some(root) = persistent { world.publish_persistent_debris(root).await.map_err(CallError::Internal)?; }
    Ok(removed)
}

pub(crate) async fn settle_npc_loss(db: Db, world: Arc<World>, system: i64, snapshot: Arc<FirstLethalSnapshot>, new_hp: [f64; 3]) -> Result<(), CallError> {
    runtime_watchdog::watch("npc-loss", "settle_npc_loss", settle_npc_loss_body(db, world, system, snapshot, new_hp)).await
}

async fn settle_npc_loss_body(db: Db, world: Arc<World>, system: i64, snapshot: Arc<FirstLethalSnapshot>, _new: [f64; 3]) -> Result<(), CallError> {
    let activity = crate::services::exploration::dungeons::instances::activity_for_npc(snapshot.item_id);
    let mut economy = if activity.is_some() { Some(infinity_economy::market::lock().await) } else { None };
    let completion = match activity {
        Some(id) => match crate::services::mercenary_dens::activities::settlement::Completion::prepare(&db, id).await {
            Ok(completion) => completion,
            Err(error) => { release(&world, system, &snapshot).await; return Err(error); }
        },
        None => None,
    };
    let gate = world.lock_condition_snapshot(system).await.map_err(db_err);
    let mut gate = match gate { Ok(gate) => Some(gate), Err(error) => { release(&world, system, &snapshot).await; return Err(error); } };
    let item = snapshot.item_id;
    let token = snapshot.token;
    let generation = snapshot.generation;
    let existing = world.with(system, move |s| s.npc_death_context(item, token, generation)).await;
    let context = match existing {
        Some(Some(context)) => Some(context),
        None => { release(&world, system, &snapshot).await; return Err(CallError::Internal(anyhow::anyhow!("NPC death actor unavailable"))); }
        Some(None) => {
            let bounty = attr(world.sde(), snapshot.victim.type_id, ATTR_ENTITY_KILL_BOUNTY, 0.0);
            let event = match death_event(&snapshot, system, bounty) { Ok(event) => event, Err(error) => { release(&world, system, &snapshot).await; return Err(error); } };
            let loot_rights = snapshot.loot_rights;
            let result = world.with(system, move |s| {
                if let Some(context) = s.npc_death_context(item, token, generation) { return Ok(Some(context)); }
                if s.combat_phase(item) != Some(crate::space::combat::CombatPhase::Dying { token })
                    || s.combat_membership_generation(item) != Some(generation) { return Ok(None); }
                let ball = s.sampled_ball(item).ok_or_else(|| anyhow::anyhow!("NPC ball unavailable"))?;

                // Freeze the ordinary wreck draw inside the first actor
                // install only; retries and later paths reuse this draft.
                let mut prepared = s.sde().and_then(|sde| super::wreck::prepare_npc_wreck(sde, &event, &ball, loot_rights));
                if let Some(wreck) = &mut prepared {
                    wreck.loot.extend(crate::services::exploration::dungeons::instances::additional_loot(ball.id, ball.type_id)?);
                }
                let frame = crate::space::snapshot::capture_fact_checkpoint(s).map_err(|error| anyhow::anyhow!("NPC fact checkpoint refused: {error:?}"))?;
                let abyssal = s.abyssal.as_ref().and_then(|room| room.objects.get(&item)).cloned();
                let context = Arc::new(NpcDeathContext { frame, event, ball, had_unknown_commit: AtomicBool::new(false), wreck: prepared, abyssal });
                Ok(s.install_npc_death_context(item, token, generation, context.clone()).then_some(context))
            }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("NPC death actor unavailable"))).and_then(|result| result.map_err(CallError::Internal));
            match result { Ok(context) => context, Err(error) => { release(&world, system, &snapshot).await; return Err(error); } }
        }
    };
    let Some(context) = context else { return Ok(()) };
    let persistent = crate::services::exploration::dungeons::instances::owns_npc(item);
    // Every reserved root and stack ID must be bound before any
    // progress::source, checkpoint or death transaction. A shortfall keeps
    // the NPC Dying with its frozen draft, releases this attempt's in-flight
    // marker and lets the existing retry + refill worker complete it later;
    // nothing is re-drawn and no partial wreck is published.
    if !persistent { match world.with(system, { let context = context.clone(); move |s| s.npc_wreck_bind_prepared(context.wreck.as_ref()) }).await {
        Some(true) => {}
        Some(false) => { release(&world, system, &snapshot).await; return Ok(()); }
        None => { release(&world, system, &snapshot).await; return Err(CallError::Internal(anyhow::anyhow!("NPC death actor unavailable"))); }
    } }
    let key = death_key(&snapshot);
    let exploration_site = crate::services::exploration::dungeons::npc_site(item);
    let exploration_participants = exploration_site.map(|_| {
        let mut participants: Vec<i64> = snapshot.contributions.iter()
            .filter(|entry| entry.damage > 0.0 && entry.context.origin == infinity_service::facts::FactOrigin::Natural)
            .map(|entry| entry.attacker_id)
            .collect();
        participants.sort_unstable();
        participants.dedup();
        participants
    });
    let stored = match crate::dao::progress::source(&db, "business", key.as_str()).await {
        Ok(stored) => stored,
        Err(error) => { release(&world, system, &snapshot).await; return Err(db_err(error)); }
    };
    if let Some(stored) = stored {
        let result = async {
            let (at, expected_context) = crate::lua::events::combat::metadata(&context.event).expect("NPC death metadata");
            let actual_context: serde_json::Value = serde_json::from_str(&stored.context).map_err(|error| CallError::Internal(error.into()))?;
            if stored.event != context.event || stored.occurred_at != at || stored.ordinal != 0
                || actual_context != serde_json::to_value(expected_context).map_err(|error| CallError::Internal(error.into()))?
                || stored.origin != expected_context.origin.as_str()
                || stored.subject_character_id != crate::lua::events::combat::subject(&context.event) {
                return Err(CallError::Internal(anyhow::anyhow!("NPC death source collision")));
            }
            let proof = if let Some(frame) = &context.frame {
                db.transaction(|tx, _: &mut ()| {
                    let frame = frame.clone();
                    Box::pin(async move {
                        if !frame.is_committed(tx).await.map_err(db_err)? {
                            return Err(CallError::Internal(anyhow::anyhow!("NPC death checkpoint incomplete")));
                        }
                        frame.verified_checkpoint(tx).await.map_err(db_err)
                    })
                }, |proof, ()| async move { Ok(proof) }).await?
            } else { Default::default() };
            let root = if persistent {
                infinity_storage::dao::items::persistent_debris::by_source(&db, item).await.map_err(db_err)?.map(|row| row.root)
            } else { None };
            let abyssal = match &context.abyssal {
                Some(object) => infinity_storage::dao::abyssal::objects::get(&db, object.object_id).await.map_err(db_err)?,
                None => None,
            };
            finalize(&world, system, &snapshot, &context, proof, root, abyssal).await?;
            Ok(())
        }.await;
        if result.is_err() { release(&world, system, &snapshot).await; }
        return result;
    }
    // A later gated checkpoint can already have committed this frame and newer HP.
    // Replaying its rows then would overwrite that newer durable condition.
    let frame_committed = if let Some(frame) = &context.frame {
        match frame.is_committed(&db).await {
            Ok(committed) => committed,
            Err(error) => { release(&world, system, &snapshot).await; return Err(db_err(error)); }
        }
    } else { false };
    let mut corporations = crate::services::projects::progress::frame_corporations(context.frame.as_deref());
    corporations.extend(crate::services::projects::progress::event_corporation(&context.event));
    let mut actors = crate::services::projects::progress::frame_actors(context.frame.as_deref());
    actors.extend(crate::services::projects::progress::event_actor(&context.event));
    if let Some(damage) = &snapshot.pending_damage {
        corporations.extend(damage.source.context.corporation_id.filter(|id| *id > 0));
        actors.extend(damage.source.actual_actor_character);
    }
    corporations.sort_unstable();
    corporations.dedup();
    actors.sort_unstable();
    actors.dedup();
    let result = db.transaction(
        |tx, outbox: &mut Outbox<DeathEffect>| {
            let context = context.clone();
            let snapshot = snapshot.clone();
            let exploration_participants = exploration_participants.clone();
            let world = world.clone();
            let completion = completion.clone();
            let corporations = corporations.clone();
            let actors = actors.clone();
            Box::pin(async move {
                infinity_storage::dao::projects::admission::source(tx, &corporations, &actors).await.map_err(db_err)?;
                let locked = match &completion {
                    Some(completion) => completion.lock_in(tx).await?,
                    None => None,
                };
                let completed_at = filetime_now();
                let written = if frame_committed {
                    if let Some(frame) = &context.frame {
                        frame.append(outbox);
                        frame.verified_checkpoint(tx).await.map_err(db_err)?
                    } else { Default::default() }
                } else {
                    super::super::checkpoint_conditions_in(tx, outbox, system, &[], context.frame.as_deref()).await?
                };
                if let Some(damage) = &snapshot.pending_damage { damage.append(outbox); }
                let abyssal = match &context.abyssal {
                    Some(object) => Some(crate::services::abyssal::death::accepted_in(tx, outbox, &world, object).await?),
                    None => None,
                };
                outbox.event_from(death_key(&snapshot), context.event.clone());
                if let GameEvent::NpcDestroyed { killer_id: Some(char_id), .. } = &context.event {
                    outbox.event_from(SourceKey::canonical("NpcKilled", death_key(&snapshot).as_str(), 0),
                        GameEvent::NpcKilled { char_id: *char_id, npc_id: item, type_id: context.ball.type_id, system_id: system });
                }
                if let (Some(site), Some(participants)) = (exploration_site, exploration_participants.as_deref()) {
                    infinity_storage::dao::exploration::add_successful_participants(tx, site, participants).await.map_err(db_err)?;
                    if persistent {
                        let natural = snapshot.source.force_origin.is_none()
                            && snapshot.source.facts.is_none_or(|source| source.context.origin == infinity_service::facts::FactOrigin::Natural);
                        infinity_storage::dao::dungeon_instances::killed(tx, item, natural, completed_at).await.map_err(db_err)?;
                    }
                }
                if let (Some(completion), Some(locked)) = (&completion, locked) {
                    completion.settle_in(tx, outbox, locked, world.sde(), completed_at).await?;
                }
                let root = if persistent {
                    persist_activity_wreck(tx, system, &context).await?
                } else { None };
                outbox.operation(DeathEffect { key: death_key(&snapshot).as_str().to_owned(), fresh: false });
                Ok::<_, CallError>((written, root, abyssal))
            })
        },
        |(written, root, abyssal), outbox| {
            let (db, world, snapshot, context, gate, economy) = (&db, &world, &snapshot, &context, &mut gate, &mut economy);
            async move {
            let removed = finalize(&world, system, &snapshot, &context, written, root, abyssal).await?;
            // Actor finalization no longer needs the snapshot gate; rewards may take the economy lock.
            drop(gate.take());
            drop(economy.take());
            let mut fresh = false;
            for effect in outbox.into_entries() {
                match effect {
                    crate::db::outbox::Effect::Notification(notification) => notification.dispatch(&world, None)?,
                    crate::db::outbox::Effect::Operation(effect) => fresh = effect.fresh,
                }
            }
            if removed && fresh {
                let killer = snapshot.source.facts.and_then(|source| {
                    let character_id = source.controller_entity()?.character_id?;
                    Some(NpcKiller { character_id, multiplier: source.npc_security_multiplier? })
                });
                finish_npc_kill(&db, &world, system, item, context.ball.clone(), killer).await?;
            }
            Ok(())
            }
        },
    ).await;
    if let Err(error) = &result {
        use infinity_storage::transaction::TransactionError;
        if error.is_retryable_transaction() && !context.had_unknown_commit.load(Ordering::SeqCst) {
            match crate::dao::progress::source(&db, "business", key.as_str()).await {
                Ok(None) => {
                    world.with(system, move |s| { s.restore_known_rollback(item, token, generation); }).await;
                }
                _ => release(&world, system, &snapshot).await,
            }
        } else {
            context.had_unknown_commit.store(true, Ordering::SeqCst);
            release(&world, system, &snapshot).await;
        }
    }
    result
}

async fn persist_activity_wreck(ex: &(impl infinity_storage::Executor + ?Sized),
    system: i64, context: &NpcDeathContext) -> Result<Option<i64>, CallError> {
    let Some(draft) = &context.wreck else { return Ok(None) };
    use infinity_storage::dao::items::{creation, transfers, loot_rights, persistent_debris::{self, DebrisMeta, DebrisKind}};
    let root = creation::positioned(ex, draft.wreck_type, draft.owner, system, draft.pos).await.map_err(db_err)?;
    loot_rights::insert(ex, root, &draft.rights).await.map_err(db_err)?;
    for &(kind, quantity) in &draft.loot {
        transfers::insert(ex, kind, draft.owner, root, infinity_core::consts::FLAG_CARGO, quantity).await.map_err(db_err)?;
    }
    let pin = crate::lua::content_policy("ship_loss")?;
    let lifetime = pin.ship_loss().ok_or_else(|| CallError::Internal(anyhow::anyhow!("ship loss policy missing")))?.debris_lifetime_seconds();
    let at = filetime_now();
    let deadline = at + lifetime * infinity_core::consts::FILETIME_SECOND;
    persistent_debris::insert(ex, &DebrisMeta { root, source_ship_id: context.ball.id,
        killmail_id: None, kind: DebrisKind::Wreck, created_at: at, expires_at: deadline }).await.map_err(db_err)?;
    crate::scheduler::schedule(ex, &crate::services::inventory::persistent_debris::job(root, deadline)).await.map_err(db_err)?;
    Ok(Some(root))
}

#[cfg(all(test, feature = "tests-combat"))] mod tests;
