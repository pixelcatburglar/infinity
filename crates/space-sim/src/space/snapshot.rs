//! Periodic persistent ship, drone and deployable position, condition and combat
//! fact checkpoints for destiny's ballpark (michelle.py). Uses game.items,
//! item_attributes and the progress journal on the system worker, including
//! shutdown flushes; the interval is operator-configured. A due checkpoint may
//! set synchronous_commit off for its own transaction; a final flush keeps the
//! connection policy and returns without a transaction when nothing is dirty,
//! so it does not wait for earlier WAL. One captured batch is shared by its
//! transaction attempts; a retry clones that handle, not the vectors. A
//! deployable writes condition and position together only after its physical
//! root lock precedes its lifecycle lock. Generic condition acknowledgement
//! never clears a guarded root, including one whose joint write succeeded.
//! Module damage, burnout, loaded charges and general cargo fuel debits share
//! this capture, transaction and membership acknowledgement. There is no
//! per-cycle resource writer. Stable activity NPC positions and remaining health
//! share this checkpoint; committed dead members reject stale captures. Other
//! ball state and persistent timers are unsupported.
use super::*;
use std::sync::atomic::Ordering;

mod facts;
pub(crate) use facts::{capture_fact_checkpoint, FactCheckpoint};
pub(in crate::space) use facts::{capture_fact_checkpoint_at, prepare_fact_checkpoint_sources};
#[cfg(all(test, feature = "tests-effects"))] pub(crate) use facts::facts_test_init;
#[derive(Clone)]
pub(super) struct Context {
    pub tx: mpsc::WeakUnboundedSender<actor::Job>,
    pub gate: Arc<tokio::sync::Mutex<()>>,
    pub state: Arc<actor::lifecycle::ActorState>,
    pub db: Db,
}

impl World {
    /// Lock the running system's checkpoint gate without loading a system.
    pub(crate) async fn lock_condition_snapshot(&self, system: i64) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let handle = self.running(system)
            .ok_or_else(|| anyhow::anyhow!("system actor unavailable for condition snapshot"))?;
        let guard = handle.gate.clone().lock_owned().await;
        if !self.running(system).is_some_and(|current| Arc::ptr_eq(&current.gate, &handle.gate)) {
            return Err(anyhow::anyhow!("system actor changed during condition snapshot lock"));
        }
        Ok(guard)
    }
}

#[derive(Clone, Copy)]
struct Position { id: i64, generation: u64, pos: infinity_core::vector::V3 }

struct SnapshotBatch {
    system: i64,
    positions: Vec<Position>,
    conditions: Vec<combat::squadron::SingleCapture>,
    squadrons: Vec<combat::squadron::SquadronCapture>,
    facts: Option<Arc<FactCheckpoint>>,
    loaded: Vec<infinity_storage::dao::items::charges::LoadedWrite>,
    modules: Vec<combat::module_condition::Capture>,
    cargo: Vec<combat::cargo::Debit>,
    unknown: Vec<infinity_storage::dao::items::charges::LoadedSlotKey>,
    deployables: Vec<super::system::persistence::EligibleRoot>,
    /// Every admitted deployable, including roots capture declined. Generic writes and
    /// generic condition acknowledgement never touch these, successful capture included.
    guarded: Vec<i64>,
    /// The system's captured NPC bounty pool writer for this checkpoint.
    bounties: Option<Arc<crate::services::bounty::npc::checkpoint::Checkpoint>>,
    position_ids: Vec<i64>,
    condition_rows: Vec<(i64, [f64; 3], i64)>,
    attribute_ids: [i32; 3],
    skyhook_repairs: Vec<(i64, i64, i64)>,
    dungeon_members: Vec<infinity_storage::dao::dungeon_instances::Member>,
}

fn bounty_err(e: infinity_service::call::CallError) -> anyhow::Error {
    match e {
        infinity_service::call::CallError::Internal(e) => e,
        infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
    }
}

fn candidates(s: &System) -> impl Iterator<Item = (i64, u64)> + '_ {
    s.persistent_balls().filter_map(|ball| {
        let &(generation, previous) = s.snapshot_positions.get(&ball.id)?;
        (ball.pos != previous).then_some((ball.id, generation))
    })
}

pub(super) fn schedule(s: &System) {
    let Some(ctx) = &s.snapshot_context else { return };
    let Ok(guard) = ctx.gate.clone().try_lock_owned() else { return };
    let Some(tx) = ctx.tx.upgrade() else { return };
    let handle = SystemHandle { tx, gate: ctx.gate.clone(), state: ctx.state.clone() };
    let db = ctx.db.clone();
    s.defer(async move {
        let _guard = guard;
        if let Err(error) = write_snapshot(&handle, &db, crate::db::transaction::CommitMode::LossTolerant).await {
            tracing::warn!(target: "infinity_server::space::snapshot", %error, "space snapshot failed");
        }
    });
}

pub(super) async fn flush(handle: SystemHandle, db: Db) -> Result<u64> {
    let before = handle.state.written.load(Ordering::SeqCst);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let worker_handle = handle.clone();
    handle.send(actor::Job::new(move |s| s.defer(async move {
        let guard = worker_handle.gate.lock().await;
        let result = write_snapshot(&worker_handle, &db, crate::db::transaction::CommitMode::Default).await
            .map(|_| worker_handle.state.written.load(Ordering::SeqCst) - before);
        drop(guard);
        drop(worker_handle);
        let _ = tx.send(result);
    }))).map_err(|_| anyhow::anyhow!("system actor stopped before position flush"))?;
    rx.await.map_err(|_| anyhow::anyhow!("position flush worker unavailable"))?
}

async fn capture_snapshot(handle: &SystemHandle, db: &Db) -> Result<Arc<SnapshotBatch>> {
    let refresh = handle.with(|s| (s.world.upgrade(), s.id, s.cargo_refreshes())).await
        .ok_or_else(|| anyhow::anyhow!("system stopped refreshing cargo"))?;
    if let (Some(world), system, ships) = refresh {
        for (ship, membership) in ships {
            world.refresh_cycle_cargo(system, ship, membership).await.map_err(bounty_err)?;
            handle.with(move |s| s.release_cargo_refresh(ship, membership)).await;
        }
    }
    let (system, positions, conditions, squadrons, facts, loaded, unknown, guarded, modules, cargo, skyhook_repairs) = handle.with(|s| {
        let (facts, at) = facts::prepare_fact_checkpoint(s).map_err(|error| anyhow::anyhow!("combat fact capture refused: {error:?}"))?;
        let positions = candidates(s).filter_map(|(id, generation)| s.ball(id).map(|ball| Position { id, generation, pos: ball.pos })).collect::<Vec<_>>();
        let captured: Vec<combat::squadron::DirtyConditionCapture> = match &facts {
            Some(frame) => frame.captures(),
            None => s.persistent_balls().filter_map(|ball| s.capture_dirty_condition(ball.id, true, at)).collect(),
        };
        let mut conditions = Vec::new();
        let mut squadrons = Vec::new();
        for capture in captured {
            match capture {
                combat::squadron::DirtyConditionCapture::Single(condition) => conditions.push(condition),
                combat::squadron::DirtyConditionCapture::Squadron(squadron) => squadrons.push(squadron),
            }
        }
        let skyhook_repairs=conditions.iter().filter_map(|condition| {
            let row=s.skyhook_row(condition.item_id)?;
            if row.item_id!=condition.item_id || row.repair_at.is_none() || row.reinforced_until.is_some() {return None;}
            let at=s.skyhook_last_hit(row.item_id)?;
            Some((row.item_id,row.revision,at+crate::services::skyhooks::deadlines::REPAIR_SECONDS*infinity_core::consts::FILETIME_SECOND))
        }).collect();
        let guarded = s.deployables_ids();
        Ok::<_, anyhow::Error>((s.id, positions, conditions, squadrons, facts, s.capture_dirty_loaded(&[]), s.unknown_loaded_keys(), guarded, s.capture_module_conditions(&[]), s.capture_cargo(&[], false), skyhook_repairs))
    }).await.ok_or_else(|| anyhow::anyhow!("system actor stopped during space snapshot"))??;
    let bounties = handle.with(|s| s.capture_npc_bounties(None)).await.ok_or_else(|| anyhow::anyhow!("system actor stopped during space snapshot"))?.map_err(bounty_err)?;
    let observed = if guarded.is_empty() { std::collections::HashMap::new() } else { infinity_storage::dao::items::positions::versions(db, &guarded, system).await? };
    let deployables = handle.with(move |s| s.deployable_snapshot(&observed)).await.ok_or_else(|| anyhow::anyhow!("system actor stopped during deployable snapshot"))?;
    let position_ids: Vec<_> = positions.iter().map(|position| position.id).collect();
    let dungeon_members = handle.with(|s| crate::services::exploration::dungeons::instances::checkpoint(s)).await
        .ok_or_else(|| anyhow::anyhow!("system stopped during dungeon checkpoint"))?;
    let condition_rows: Vec<_> = conditions.iter().map(|condition| (condition.item_id, [condition.shield, condition.armor_damage, condition.hull_damage], condition.sampled_at)).collect();
    Ok(Arc::new(SnapshotBatch { system, positions, conditions, squadrons, facts, loaded, modules, cargo, unknown, deployables, guarded, bounties, position_ids, condition_rows, attribute_ids: [infinity_core::consts::dogma::ATTR_SHIELD_CHARGE, infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE, infinity_core::consts::dogma::ATTR_HULL_DAMAGE], skyhook_repairs, dungeon_members }))
}

async fn persist_snapshot(db: &Db, batch: &Arc<SnapshotBatch>, mode: crate::db::transaction::CommitMode) -> Result<(std::collections::HashSet<i64>, Vec<i64>, Vec<infinity_storage::dao::items::charges::LoadedSlotKey>, Vec<super::system::persistence::WrittenRoot>, Vec<combat::squadron::SquadronSave>)> {
    db.transaction_with_commit::<_, _, infinity_storage::Error, crate::db::outbox::Outbox<()>, _, _, _>(mode, |tx, outbox| {
        let batch = Arc::clone(batch);
        Box::pin(async move {
            let corporations = crate::services::projects::progress::frame_corporations(batch.facts.as_deref());
            let actors = crate::services::projects::progress::frame_actors(batch.facts.as_deref());
            infinity_storage::dao::projects::admission::source(tx, &corporations, &actors).await?;
            if let Some(facts) = &batch.facts { facts.append(outbox); }
            for &(item, revision, repair_at) in &batch.skyhook_repairs {
                infinity_storage::dao::skyhooks::checkpoint_repair(tx,item,revision,repair_at).await?;
            }
            let mut roots: Vec<_> = batch.guarded.clone();
            roots.extend(batch.position_ids.iter().copied());
            roots.extend(batch.condition_rows.iter().map(|row| row.0));
            roots.extend(batch.loaded.iter().map(|row| row.ship));
            roots.extend(batch.squadrons.iter().map(|capture| capture.item_id));
            roots.extend(batch.modules.iter().map(|capture| capture.row.ship));
            roots.extend(batch.cargo.iter().map(|debit| debit.before.location_id));
            roots.sort_unstable();
            roots.dedup();
            let requests: Vec<_> = roots.iter().map(|&item_id| infinity_storage::dao::items::parent_locks::LockRequest { item_id, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update }).collect();
            let locked_roots = infinity_storage::dao::items::parent_locks::lock(tx, &[], &requests).await?;
            let mut lifecycle = Vec::new();
            for id in &batch.guarded { if let Some(row) = infinity_storage::dao::items::space_items::lock(tx, *id).await? { lifecycle.push(row); } }
            let sources: Vec<_> = batch.deployables.iter().filter_map(|root| locked_roots.row(root.item_id).cloned()).collect();
            let rejected: std::collections::HashSet<i64> = super::system::persistence::excluded(&batch.deployables, &lifecycle, &sources).into_iter().map(|root| root.item_id).collect();
            let mut written_deployables = Vec::new();
            for root in &batch.deployables {
                if rejected.contains(&root.item_id) { continue; }
                let Some(source) = sources.iter().find(|source| source.item_id == root.item_id) else { continue; };
                if let Some(written) = super::system::persistence::write_eligible(tx, root, source).await? { written_deployables.push(written); }
            }
            let excluded: std::collections::HashSet<i64> = batch.guarded.iter().copied().collect();
            let tokens = if batch.position_ids.is_empty() { HashMap::new() } else { infinity_storage::dao::items::positions::versions(tx, &batch.position_ids, batch.system).await? };
            let written_conditions = if batch.condition_rows.is_empty() { Vec::new() } else {
                let rows: Vec<_> = batch.condition_rows.iter().copied().filter(|row| !excluded.contains(&row.0)).collect();
                if rows.is_empty() { Vec::new() } else { infinity_storage::dao::items::dogma::save_conditions(tx, batch.system, &batch.attribute_ids, &rows).await? }
            };
            let written_positions = if batch.position_ids.is_empty() { std::collections::HashSet::new() } else {
                let eligible: Vec<_> = batch.positions.iter().filter(|position| tokens.contains_key(&position.id) && !excluded.contains(&position.id)).collect();
                if eligible.is_empty() { std::collections::HashSet::new() } else {
                    let ids: Vec<_> = eligible.iter().map(|position| position.id).collect();
                    let versions: Vec<_> = eligible.iter().map(|position| tokens[&position.id].as_str()).collect();
                    let xs: Vec<_> = eligible.iter().map(|position| position.pos[0]).collect();
                    let ys: Vec<_> = eligible.iter().map(|position| position.pos[1]).collect();
                    let zs: Vec<_> = eligible.iter().map(|position| position.pos[2]).collect();
                    infinity_storage::dao::items::positions::save_snapshot(tx, &ids, &versions, &xs, &ys, &zs, batch.system).await?
                }
            };
            let matched_loaded = infinity_storage::dao::items::charges::save_absolute(tx, &batch.loaded).await?;
            combat::cargo::settle(tx, &batch.cargo).await.map_err(|error| infinity_storage::Error::Progress(bounty_err(error)))?;
            crate::services::effects::heat::damage::checkpoint(tx, &batch.modules).await
                .map_err(|error| infinity_storage::Error::Progress(bounty_err(error)))?;
            let squadron_saves = crate::services::combat::checkpoint_squadron_captures(tx, &batch.squadrons).await.map_err(|error| infinity_storage::Error::Progress(bounty_err(error)))?;
            if let Some(bounties) = &batch.bounties { bounties.write_in(tx).await.map_err(|error| infinity_storage::Error::Progress(bounty_err(error)))?; }
            infinity_storage::dao::dungeon_instances::checkpoint(tx, &batch.dungeon_members).await?;
            Ok((written_positions, written_conditions, matched_loaded, written_deployables, squadron_saves))
        })
    }, |result, _| async move { Ok(result) }).await.map_err(Into::into)
}

async fn acknowledge_snapshot(handle: &SystemHandle, batch: Arc<SnapshotBatch>, written: (std::collections::HashSet<i64>, Vec<i64>, Vec<infinity_storage::dao::items::charges::LoadedSlotKey>, Vec<super::system::persistence::WrittenRoot>, Vec<combat::squadron::SquadronSave>)) -> Result<Vec<infinity_storage::dao::items::charges::LoadedSlotKey>> {
    let (written_positions, written_conditions, matched_loaded, written_deployables, squadron_saves) = written;
    let batch = Arc::try_unwrap(batch).map_err(|_| anyhow::anyhow!("space snapshot batch still shared during acknowledgement"))?;
    handle.with(move |system| {
        acknowledge(system, batch.positions, &written_positions);
        system.acknowledge_module_conditions(&batch.modules);
        system.acknowledge_cargo(&batch.cargo);
        let guarded: std::collections::HashSet<i64> = batch.guarded.iter().copied().collect();
        let generic_saved: std::collections::HashSet<i64> = written_conditions.into_iter().filter(|item| !guarded.contains(item)).collect();
        for condition in &batch.conditions {
            if generic_saved.contains(&condition.item_id) { system.acknowledge_condition(condition.item_id, condition.generation, condition.revision); }
        }
        let mut saved_conditions = generic_saved;
        saved_conditions.extend(written_deployables.iter().map(|root| root.item_id));
        for written in &written_deployables {
            if let Some(captured) = batch.deployables.iter().find(|root| root.item_id == written.item_id && root.position_version == written.position_version) {
                system.acknowledge_deployable(captured, written);
            }
        }
        let checkpoint = combat::squadron::CommittedCheckpoint { singles: saved_conditions.iter().copied().collect(), saves: squadron_saves };
        if let Some(facts) = &batch.facts { facts.acknowledge(system, &checkpoint); }
        for save in &checkpoint.saves { system.acknowledge_squadron_save(save.item_id, save.generation, save.revision, &save.saved, save.complete); }
        let matched: std::collections::HashSet<_> = matched_loaded.into_iter().collect();
        let saved: Vec<_> = batch.loaded.iter().filter(|row| matched.contains(&row.key())).cloned().collect();
        let missed: Vec<_> = batch.loaded.iter().filter(|row| !matched.contains(&row.key())).map(|row| row.key()).collect();
        system.clear_saved_loaded(&saved);
        system.invalidate_held_loaded(&missed);
        system.unknown_loaded_keys()
    }).await.ok_or_else(|| anyhow::anyhow!("system actor stopped acknowledging space snapshot"))
}
async fn write_snapshot(handle: &SystemHandle, db: &Db, mode: crate::db::transaction::CommitMode) -> Result<u64> {
    let pending_receipts = handle.with(|system| system.bounty_pending_receipts(None)).await.ok_or_else(|| anyhow::anyhow!("system actor stopped during space snapshot"))?;
    if !pending_receipts.is_empty() {
        let world = handle.with(|system| system.combat_world()).await.flatten().ok_or_else(|| anyhow::anyhow!("world stopped during bounty snapshot"))?;
        for receipt in pending_receipts {
            let outcome = db.transaction(|tx, _: &mut ()| { let receipt = receipt.clone(); Box::pin(async move { receipt.resolve_in(tx).await.map_err(|error| infinity_storage::Error::Progress(bounty_err(error))) }) }, |outcome, ()| async move { Ok(outcome) }).await?;
            receipt.settle(&world, outcome).await.map_err(bounty_err)?;
        }
    }
    let batch = capture_snapshot(handle, db).await?;
    if batch.positions.is_empty() && batch.conditions.is_empty() && batch.squadrons.is_empty() && batch.facts.is_none() && batch.loaded.is_empty() && batch.modules.is_empty() && batch.cargo.is_empty() && batch.bounties.is_none() && batch.deployables.is_empty() && batch.dungeon_members.is_empty() {
        if !batch.unknown.is_empty() { reseed_unknown(handle, db, batch.system, batch.unknown.clone()).await; }
        return Ok(0);
    }
    let mode = if batch.bounties.is_some() { crate::db::transaction::CommitMode::Default } else { mode };
    let written = persist_snapshot(db, &batch, mode).await?;
    let count = (written.0.len() + written.3.len()) as u64;
    handle.state.written.fetch_add(count, Ordering::SeqCst);
    let bounties = batch.bounties.clone();
    let system = batch.system;
    let retry = acknowledge_snapshot(handle, batch, written).await?;
    if let Some(bounties) = bounties {
        let world = handle.with(|system| system.combat_world()).await.flatten().ok_or_else(|| anyhow::anyhow!("world stopped during bounty snapshot ack"))?;
        bounties.acknowledge(&world).await.map_err(bounty_err)?;
    }
    if !retry.is_empty() { reseed_unknown(handle, db, system, retry).await; }
    Ok(count)
}

/// Retry the narrow fresh read for held/unknown slots under this gate; a
/// failed reseed leaves the slots held for the next snapshot period.
async fn reseed_unknown(handle: &SystemHandle, db: &Db, system: i64, keys: Vec<infinity_storage::dao::items::charges::LoadedSlotKey>) {
    let Some(world) = handle.with(|s| s.combat_world()).await.flatten() else { return };
    if let Err(error) = crate::services::combat::loaded::reseed_held(db, &world, system, &keys).await {
        tracing::warn!(target: "infinity_server::space::snapshot", ?error, system, "loaded snapshot reseed failed");
    }
}

fn acknowledge(s: &mut System, positions: Vec<Position>, succeeded: &std::collections::HashSet<i64>) {
    for p in positions {
        if succeeded.contains(&p.id) {
            if let Some((generation, previous)) = s.snapshot_positions.get_mut(&p.id) {
                if *generation == p.generation { *previous = p.pos; }
            }
        }
    }
}

#[cfg(all(test, feature = "tests-space"))] mod tests;

impl super::World {
    /// Seal immutable corporation or participant-actor source batches outside
    /// terminal locks; never reconstruct their membership from current sessions.
    pub(crate) async fn flush_project_sources(&self, corporations: &[i64], actors: &[i64]) -> Result<()> {
        let handles: Vec<_> = infinity_core::poison::lock_or_exit(self.systems.lock())
            .values().filter(|handle| !handle.is_closed()).cloned().collect();
        for handle in handles {
            let corporations = corporations.to_vec();
            let actors = actors.to_vec();
            let relevant = handle.with(move |system| {
                let frame = capture_fact_checkpoint(system).map_err(|error| anyhow::anyhow!("project source capture: {error:?}"))?;
                Ok::<_, anyhow::Error>(frame.as_ref().is_some_and(|frame| frame.events().any(|captured|
                    crate::services::projects::progress::event_corporation(&captured.event).is_some_and(|corporation| corporations.contains(&corporation))
                    || crate::services::projects::progress::event_actor(&captured.event).is_some_and(|actor| actors.contains(&actor)))))
            }).await.ok_or_else(|| anyhow::anyhow!("system actor stopped during project source preparation"))??;
            if relevant { flush(handle, self.db.clone()).await?; }
        }
        Ok(())
    }
}
