//! Recovery of an owned unpiloted hull into the active ship's maintenance bay.
//! `menusvc.RealScoopSMA` sends one object ID and ignores the empty result.
//! Game item custody and assembly, actor condition and loaded quantities are
//! settled together; only the root moves, and the pilot never changes ships.
//! Foreign hulls, capsules and piloted hulls are not supported. An uncertain
//! transaction is reconciled by the existing pending-combat worker, never replayed.
use std::sync::{Arc, Mutex};
use infinity_core::consts::{CATEGORY_SHIP, FLAG_SHIP_HANGAR, GROUP_CAPSULE, MAX_CARGO_CONTAINER_TRANSFER_DISTANCE};
use marshal::Value;
use infinity_storage::dao::{characters::selection, items::{boarding, inventory, loading::{Item, ItemQuery}, parent_locks::{LockRequest, LockStrength}, ship_appearance}, transaction_attempt::{self, AttemptStatus}};
use crate::db::{Db, outbox::Outbox};
use infinity_service::{call::db_err, identity::Identity, items::load_items};
use crate::services::{Call, CallError, CallResult, Client,
    combat::loaded::{self, LoadedHolds}, inventory::{access::Container, destination::Custody,
    movement, reachability::{Endpoint, Reachability}}};
use infinity_service::items::custody as destination;
use crate::space::{World, combat::{CombatPhase, squadron::CommittedCheckpoint}, system::boarding::CombatTransition};
use super::unavailable;

// Keep every native attempt: a retry must not erase evidence of an earlier one.
#[derive(Clone)]
struct Attempt { xid: String, written: Option<CommittedCheckpoint> }
type Attempts = Arc<Mutex<Vec<Attempt>>>;

#[derive(Clone)]
struct Source {
    item: Item,
    appearance: ship_appearance::StoredAppearance,
    persistent: u64,
}

fn physical(item: &Item, owner: i64, system: i64) -> bool {
    item.owner_id == owner && item.location_id == system && item.flag_id == 0
        && item.category_id == i64::from(CATEGORY_SHIP) && item.singleton && item.quantity == 1
}

/// Publish only into the exact membership reserved before the transaction.
async fn retire(world: &World, system: i64, source: &Source, transition: &CombatTransition, written: CommittedCheckpoint) -> bool {
    let id = source.item.item_id;
    let persistent = source.persistent;
    let Some((token, snapshot)) = transition.entries.first() else { return false };
    let (token, generation) = (*token, snapshot.generation);
    let facts = transition.facts.clone();
    world.with(system, move |s| {
        if s.persistent_generation(id) != Some(persistent)
            || s.combat_membership_generation(id) != Some(generation)
            || s.combat_phase(id) != Some(CombatPhase::Transition { token }) { return false; }
        if let Some(facts) = facts { facts.acknowledge(s, &written); }
        s.commit_combat_transition(id, token) && s.remove_ball(id).is_some()
    }).await.unwrap_or(false)
}

/// Native commit evidence and the exact postimage are both required. A location
/// alone cannot establish that this operation committed its condition checkpoint.
async fn outcome(db: &Db, source: &Source, host: i64, attempts: &Attempts,
    facts: Option<Arc<crate::space::snapshot::FactCheckpoint>>) -> Result<Option<(bool, CommittedCheckpoint)>, CallError> {
    let attempts = infinity_core::poison::lock_or_exit(attempts.lock()).clone();
    let source = source.clone();
    db.transaction(|tx, _: &mut ()| {
        let source = source.clone(); let attempts = attempts.clone(); let facts = facts.clone();
        Box::pin(async move {
            infinity_storage::dao::items::ship::lock_reload_ship(tx, source.item.item_id).await.map_err(db_err)?;
            let mut committed = None;
            let mut aborted = true;
            for attempt in &attempts {
                match transaction_attempt::status_in(tx, &attempt.xid).await.map_err(db_err)? {
                    AttemptStatus::Committed => {
                        let Some(written) = &attempt.written else { return Ok(None) };
                        committed = Some(written.clone());
                    }
                    AttemptStatus::Aborted => {}
                    AttemptStatus::Unknown => aborted = false,
                }
            }
            let current = ship_appearance::load(tx, source.item.item_id).await.map_err(db_err)?;
            let Some(current) = current else { return Ok(None) };
            if current.assembly != source.appearance.assembly || current.hull.type_id != source.item.type_id
                || current.hull.owner_id != source.item.owner_id { return Ok(None); }
            if let Some(written) = committed {
                if current.hull.location_id != host || current.hull.flag_id != FLAG_SHIP_HANGAR { return Ok(None); }
                if let Some(facts) = facts {
                    if !facts.is_committed(tx).await.map_err(db_err)? { return Ok(None); }
                    // The committed native attempt and its complete typed receipt prove
                    // the checkpoint; collateral HP may since have advanced.
                }
                Ok(Some((true, written)))
            } else if aborted && current.hull == source.appearance.hull
                && boarding::unselected(tx, source.item.item_id).await.map_err(db_err)? {
                Ok(Some((false, CommittedCheckpoint::default())))
            } else { Ok(None) }
        })
    }, |value, ()| async move { Ok(value) }).await
}

async fn pending(db: Db, world: &Arc<World>, system: i64, source: Source, host: i64,
    transition: &CombatTransition, attempts: Attempts) {
    let Some((token, snapshot)) = transition.entries.first() else { return };
    let (id, token, generation) = (snapshot.item_id, *token, snapshot.generation);
    let persistent = source.persistent;
    let facts = transition.facts.clone();
    let weak = Arc::downgrade(world);
    let callback: Arc<dyn Fn() -> crate::space::NpcFuture + Send + Sync> = Arc::new(move || {
        let Some(world) = weak.upgrade() else { return Box::pin(async {}) };
        let db = db.clone(); let source = source.clone(); let attempts = attempts.clone(); let facts = facts.clone();
        Box::pin(async move {
            let _market = infinity_economy::market::lock().await;
            let _ship_guards = world.lock_ships(&[host, id]).await;
            let Ok(_gate) = world.lock_condition_snapshot(system).await else {
                world.with(system, move |s| s.release_pending_combat(id, token, generation)).await;
                return;
            };
            if !loaded::fresh_gate(&db, &world, system, &[host, id]).await {
                world.with(system, move |s| s.release_pending_combat(id, token, generation)).await;
                return;
            }
            let result = outcome(&db, &source, host, &attempts, facts.clone()).await;
            world.with(system, move |s| {
                if s.persistent_generation(id) != Some(persistent)
                    || s.combat_membership_generation(id) != Some(generation) { return; }
                match result {
                    Ok(Some((true, written))) => {
                        if let Some(facts) = facts { facts.acknowledge(s, &written); }
                        if s.commit_combat_transition(id, token) { s.remove_ball(id); }
                    }
                    Ok(Some((false, _))) => { s.cancel_combat_transition(id, token, generation); }
                    _ => { s.release_pending_combat(id, token, generation); }
                }
            }).await;
        })
    });
    let initial = callback.clone();
    if world.with(system, move |s| s.mark_pending_transition(id, token, generation, callback)).await.unwrap_or(false) {
        initial().await;
    }
}

pub(in crate::services::ship) async fn scoop(c: &mut Client, call: &Call<'_>) -> CallResult {
    let [Value::Int(target)] = call.args else { return Err(unavailable()) };
    let target = *target;
    let empty_kwargs = match call.kwargs { Value::None => true, Value::Dict(rows) => rows.is_empty(), _ => false };
    if target <= 0 || !empty_kwargs { return Err(unavailable()); }
    let (station, system) = crate::services::current_location_binding(c, call).ok_or_else(unavailable)?;
    if station.is_some() { return Err(unavailable()); }
    let identity = Identity { system_id: Some(system), ..Identity::from_session(&c.session) };
    let owner = identity.char_id;
    let host = identity.ship_id.filter(|id| *id > 0 && *id != target).ok_or_else(unavailable)?;
    if owner <= 0 { return Err(unavailable()); }
    let expected = c.world.online_session(owner).ok_or_else(unavailable)?;
    if expected.character_id != owner || expected.user_id != Some(c.login.user_id)
        || expected.session_id != c.session.sid || expected.ship_id != Some(host)
        || expected.system_id != Some(system) || expected.station_id.is_some() { return Err(unavailable()); }
    let selected = selection::selected(&c.db, owner, c.login.user_id).await.map_err(db_err)?.ok_or_else(unavailable)?;
    if selected.station_id.is_some() || selected.solar_system_id != system
        || selection::ship_id(&c.db, owner).await.map_err(db_err)? != Some(host) { return Err(unavailable()); }
    let world = c.world.clone(); let db = c.db.clone(); let sde = c.sde.clone();
    let admission = world.admission(system).map_err(db_err)?;
    let engaged = LoadedHolds::arm(&world, &[(system, host), (system, target)], unavailable()).await?;
    let market = infinity_economy::market::lock().await;
    let ship_guards = world.lock_ships(&[host, target]).await;
    admission.check().map_err(db_err)?;
    let mut holds = LoadedHolds::lock(&world, engaged, unavailable()).await?;
    let host_item = load_items(&db, &sde, ItemQuery::Id(host)).await.map_err(db_err)?.pop().ok_or_else(unavailable)?;
    let item = load_items(&db, &sde, ItemQuery::Id(target)).await.map_err(db_err)?.pop().ok_or_else(unavailable)?;
    let appearance = ship_appearance::load(&db, target).await.map_err(db_err)?.ok_or_else(unavailable)?;
    if !physical(&host_item, owner, system) || !physical(&item, owner, system)
        || item.group_id == i64::from(GROUP_CAPSULE)
        || !boarding::unselected(&db, target).await.map_err(db_err)? { return Err(unavailable()); }
    let endpoint = Endpoint { location: host, flag: FLAG_SHIP_HANGAR };
    let reach = Reachability::capture(&identity, &db, &world, Some(system), &[endpoint]).await?;
    let host_ancestry = infinity_storage::dao::items::deliveries::ancestry(&db, host).await.map_err(db_err)?;
    let target_ancestry = infinity_storage::dao::items::deliveries::ancestry(&db, target).await.map_err(db_err)?;
    let expected_actor = expected.clone();
    let host_type = host_item.type_id;
    let target_type = item.type_id;
    let (persistent, transition) = world.with(system, move |s| {
        if !s.combat_session_current(owner, Some(&expected_actor)) { return Err(unavailable()); }
        let (host_ball, _) = s.authorize_own_hull(owner, host).map_err(|_| unavailable())?;
        let ball = s.sampled_ball(target).ok_or_else(unavailable)?;
        if host_ball.type_id != host_type || ball.type_id != target_type || ball.owner_id != owner
            || ball.char_id.is_some() || ball.interactive || ball.mode == crate::space::MODE_WARP || ball.cloak != 0
            || !s.visible_to(owner, target) || !ball.radius.is_finite() || ball.radius < 0.0
            || !ball.pos.iter().chain(ball.vel.iter()).all(|v| v.is_finite())
            || crate::space::dist(host_ball.pos, ball.pos) - f64::from(host_ball.radius) - f64::from(ball.radius)
                > MAX_CARGO_CONTAINER_TRANSFER_DISTANCE { return Err(unavailable()); }
        let persistent = s.persistent_generation(target).ok_or_else(unavailable)?;
        let transition = s.begin_condition_transitions(&[target]).ok_or_else(unavailable)?;
        Ok((persistent, transition))
    }).await.ok_or_else(unavailable)??;
    let source = Source { item, appearance, persistent };
    let user = c.login.user_id;
    let attempts: Attempts = Arc::new(Mutex::new(Vec::new()));
    let job_world = world.clone();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let submitted = world.with(system, move |s| s.defer_condition_transition(transition, move |transition| async move {
        let ship_guards = ship_guards;
        let states: Vec<_> = transition.entries.iter().map(|(_, snapshot)| snapshot.clone()).collect();
        let facts = transition.facts.clone();
        let writes = holds.settlement();
        holds.may_execute();
        let result = if job_world.online_session(owner).as_ref() != Some(&expected) || admission.check().is_err() {
            Err(unavailable())
        } else { db.transaction(|tx, outbox: &mut Outbox| {
            let sde = sde.clone(); let source = source.clone();
            let reach = reach.clone(); let host_ancestry = host_ancestry.clone(); let target_ancestry = target_ancestry.clone();
            let writes = writes.clone(); let states = states.clone(); let facts = facts.clone(); let attempts = attempts.clone();
            Box::pin(async move {
                let xid = transaction_attempt::current_in(tx).await.map_err(db_err)?;
                let ordinal = {
                    let mut attempts = infinity_core::poison::lock_or_exit(attempts.lock());
                    let ordinal = attempts.len();
                    attempts.push(Attempt { xid, written: None });
                    ordinal
                };
                selection::lock_character(tx, owner).await.map_err(db_err)?;
                let roots = [host, target];
                let closure = inventory::descendants(tx, &roots).await.map_err(db_err)?;
                let mut ids = closure.clone();
                ids.extend(host_ancestry.iter().chain(target_ancestry.iter()).map(|row| row.item_id));
                ids.sort_unstable(); ids.dedup();
                let requests: Vec<_> = ids.into_iter().map(|item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
                let locks = destination::lock_items(tx, &sde, &requests, &[]).await?;
                if roots.iter().any(|id| locks.row(*id).is_none())
                    || inventory::descendants(tx, &roots).await.map_err(db_err)? != closure
                    || infinity_storage::dao::items::deliveries::ancestry(tx, host).await.map_err(db_err)? != host_ancestry
                    || infinity_storage::dao::items::deliveries::ancestry(tx, target).await.map_err(db_err)? != target_ancestry
                    || !boarding::guard_current(tx, owner, user, host, system, host_type).await.map_err(db_err)?
                    || !boarding::unselected(tx, target).await.map_err(db_err)?
                    || ship_appearance::load(tx, target).await.map_err(db_err)?.as_ref() != Some(&source.appearance)
                    || !infinity_storage::dao::items::space_ships::claim_unpiloted(tx, target, target_type, owner, system).await.map_err(db_err)? {
                    return Err(unavailable());
                }
                writes.settle_in(tx, outbox).await?;
                let written = crate::space::system::boarding::transitions::checkpoint(tx, outbox, system, &states, facts.as_deref()).await?;
                let item = load_items(tx, &sde, ItemQuery::Id(target)).await.map_err(db_err)?.pop().ok_or_else(unavailable)?;
                if !physical(&item, owner, system) || item.type_id != target_type { return Err(unavailable()); }
                let destination = movement::authority::authorize_destination(tx, &sde, &identity, &reach,
                    &Container::Item(host), Some(FLAG_SHIP_HANGAR)).await?.ok_or_else(unavailable)?;
                movement::move_core(tx, &sde, outbox, &item, &destination, None, Custody::Preserve,
                    &locks, None, None, owner).await?.ok_or_else(unavailable)?;
                outbox.event(crate::lua::events::GameEvent::ItemsMoved {
                    char_id: owner, item_id: target, from_location_id: system, to_location_id: host, quantity: 1,
                });
                infinity_core::poison::lock_or_exit(attempts.lock())[ordinal].written = Some(written.clone());
                Ok(written)
            })
        }, |written, outbox| async move { Ok((written, outbox)) }).await };
        let result = match result {
            Ok((written, outbox)) => {
                let retired = retire(&job_world, system, &source, &transition, written).await;
                if let Err(error) = crate::services::inventory::notifications::dispatch_pilot((), outbox, &job_world, owner) {
                    tracing::warn!(target: "infinity_server::services::ship::stored::scoop", system, target, ?error, "committed maintenance scoop notification failed");
                }
                if retired { Ok(()) } else { Err(CallError::Internal(anyhow::anyhow!("maintenance scoop scene retirement failed"))) }
            }
            Err(error) => Err(error),
        };
        let result = holds.finish(&db, &job_world, result, &[]).await;
        drop(ship_guards);
        drop(market);
        if result.is_err() { pending(db, &job_world, system, source, host, &transition, attempts).await; }
        let _ = sender.send(result);
    })).await.unwrap_or(false);
    if !submitted { return Err(unavailable()); }
    receiver.await.map_err(|error| CallError::Internal(error.into()))??;
    Ok(Value::None)
}
