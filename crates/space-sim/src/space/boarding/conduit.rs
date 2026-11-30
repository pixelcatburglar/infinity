//! Atomic black-ops and industrial Conduit settlement for cynoTravelSvc.py.
//! One source cohort shares one condition checkpoint, fuel payment, transaction
//! and actor publication. Items, character locations, jump timers, combat facts
//! and bounty buckets use their existing persistence owners. Arbitrary
//! multi-source transfers and commit-unknown recovery are not supported.
use super::*;
use infinity_core::session::OnlineSession;
use infinity_service::call::{db_err, notify_error};
use crate::services::ship::{conduit::{Arrival, Cost}, jump_drive};

#[path = "conduit/admission.rs"]
mod admission;
use admission::{Admission, Scopes};

type Completion = Box<dyn FnOnce(Result<Vec<Arrival>, CallError>) + Send>;
type Bounties = Vec<Arc<crate::services::bounty::npc::checkpoint::Checkpoint>>;

pub(crate) struct Member {
    pub expected: OnlineSession,
    pub prepared: PreparedShip,
    pub position: infinity_core::vector::V3,
    pub fatigue: f64,
    pub sender: NotifyTx,
}

pub(crate) struct Plan {
    pub source: i64,
    pub dest: i64,
    pub ancestry: (i64, i64),
    pub cloak_until: i64,
    pub members: Vec<Member>,
    pub anchor: i64,
    pub cost: Cost,
}

#[derive(Clone)]
struct Traveler {
    expected: OnlineSession,
    ship: i64,
    position: infinity_core::vector::V3,
    fatigue: f64,
}

fn unavailable() -> CallError {
    notify_error(infinity_core::messages::ship::JUMP_SOURCE_UNAVAILABLE)
}

fn invariant(ok: bool, source: i64, anchor: i64) {
    if !ok {
        infinity_core::poison::fatal("committed Conduit publication failed", std::panic::Location::caller(), Some((source, Some(anchor))));
    }
}

impl World {
    /// Success means the owned worker accepted the entire operation. Its
    /// completion owns every real session terminal, independent of this receipt.
    pub(crate) async fn checkpoint_conduit(&self, db: Db, plan: Plan, transition: CombatTransition,
        market: infinity_economy::market::economy_lock::Guard,
        gates: Vec<tokio::sync::OwnedMutexGuard<()>>,
        admissions: (crate::space::containment::ActorAdmission, Option<crate::space::containment::ActorAdmission>),
        completion: Completion) -> Result<(), CallError> {
        let world = transition.world().ok_or_else(unavailable)?;
        let mut ships = std::collections::HashSet::new();
        let mut characters = std::collections::HashSet::new();
        if plan.members.is_empty() || plan.members.len() != transition.entries.len()
            || !plan.members.iter().any(|member| member.expected.character_id == plan.anchor) {
            return Err(unavailable());
        }
        for member in &plan.members {
            let ship = member.prepared.ball.id;
            let character = member.expected.character_id;
            let state = transition.entries.iter().find(|(_, state)| state.item_id == ship).ok_or_else(unavailable)?;
            if !ships.insert(ship) || !characters.insert(character)
                || member.expected.system_id != Some(plan.source)
                || member.expected.ship_id != Some(ship)
                || member.prepared.ball.char_id != Some(character)
                || !member.prepared.valid_transfer(&state.1) {
                return Err(unavailable());
            }
        }
        let source = plan.source;
        let dest = plan.dest;
        // S excludes concurrent hull installation; this actor turn checks every
        // loaded obligation and fit before reserving any population budget.
        let (plan, mut population) = world.with(dest, move |s| {
            if source != dest && !plan.members.iter().all(|member| {
                member.prepared.transfer_destination_available(s)
                    && s.pilot_ball(member.expected.character_id).is_none()
            }) { return Err(unavailable()); }
            let population = if source == dest { None } else {
                Some(Admission::reserve(s.registry.clone(), dest,
                    plan.members.iter().map(|member| member.expected.character_id).collect(), s.population())?)
            };
            Ok((plan, population))
        }).await.ok_or_else(unavailable)??;
        let scopes = if source == dest { None } else {
            Some(Scopes::prepare(world.clone(), dest, transition.scopes.clone()).await?)
        };
        let (coordinator, alive) = tokio::sync::oneshot::channel::<()>();
        let submitted = self.with(source, move |s| {
            if coordinator.is_closed() {
                let mut transition = transition;
                for (token, state) in &transition.entries {
                    s.cancel_combat_transition(state.item_id, *token, state.generation);
                }
                transition.disarm();
                drop(transition);
                drop(scopes);
                drop(population);
                drop(gates);
                drop(market);
                drop(completion);
                return false;
            }
            s.defer_condition_transition(transition, move |mut transition| async move {
            let mut bounties = Vec::new();
            let mut payment = None;
            let mut loaded = transition.held_loaded.take();
            if let Some(hold) = loaded.as_mut() { hold.may_execute(); }
            let result = execute(&world, &db, plan, &transition, &admissions, &mut bounties, &mut payment).await;
            if result.is_ok() {
                if let Some(hold) = loaded.take() {
                    crate::services::combat::loaded::commit_disposition(&world, source, hold).await;
                }
                if let Some(population) = population.as_mut() { population.commit(); }
            } else {
                let entries: Vec<_> = transition.entries.iter().map(|(token, state)| (state.item_id, *token, state.generation)).collect();
                world.with(source, move |s| {
                    if let Some((ship, generation, token, payment)) = payment {
                        payment.rollback(s, ship, generation, token);
                    }
                    for (ship, token, generation) in entries { s.cancel_combat_transition(ship, token, generation); }
                }).await;
                if let Some(mut hold) = loaded.take() { hold.in_flight = false; drop(hold); }
                for receipt in &bounties {
                    let _ = receipt.settle(&world, crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged).await;
                }
            }
            // No owner is released while it could race source reservations or
            // game locks. Source Q has reached its explicit disposition above.
            drop(scopes);
            drop(population);
            drop(gates);
            transition.release_ship_guards();
            drop(market);
            completion(result);
            })
        }).await.unwrap_or(false);
        drop(alive);
        if !submitted { return Err(unavailable()); }
        Ok(())
    }
}

async fn capture_bounties(world: &World, db: &Db, source: i64, travelers: &[Traveler], receipts: &mut Bounties)
    -> Result<(), CallError> {
    for traveler in travelers {
        let character = traveler.expected.character_id;
        for receipt in world.with(source, move |s| s.bounty_pending_receipts(Some(character))).await.ok_or_else(unavailable)? {
            let outcome = crate::services::bounty::npc::resolve_receipt(db, &receipt).await?;
            receipt.settle(world, outcome).await?;
        }
        if let Some(receipt) = world.with(source, move |s| s.capture_npc_bounties(Some(character))).await.ok_or_else(unavailable)?? {
            receipts.push(receipt);
        }
    }
    Ok(())
}

type Payment = (i64, u64, u64, crate::services::combat::groups_health::jump_drive::Payment);

async fn execute(world: &Arc<World>, db: &Db, plan: Plan, transition: &CombatTransition,
    admissions: &(crate::space::containment::ActorAdmission, Option<crate::space::containment::ActorAdmission>),
    bounties: &mut Bounties, payment: &mut Option<Payment>) -> Result<Vec<Arrival>, CallError> {
    admissions.0.check().map_err(db_err)?;
    if let Some(admission) = &admissions.1 { admission.check().map_err(db_err)?; }
    let Plan { source, dest, ancestry, cloak_until, members, anchor, cost } = plan;
    let travelers: Arc<Vec<_>> = Arc::new(members.iter().map(|member| Traveler { expected: member.expected.clone(),
        ship: member.prepared.ball.id, position: member.position, fatigue: member.fatigue }).collect());
    capture_bounties(world, db, source, &travelers, bounties).await?;
    let mut occurrences = Vec::with_capacity(travelers.len());
    for _ in travelers.iter() { occurrences.push(infinity_storage::dao::map_telemetry::next_occurrence(db).await.map_err(db_err)?); }
    let now = filetime_now();
    let anchor_ship = travelers.iter().find(|member| member.expected.character_id == anchor).ok_or_else(unavailable)?.ship;
    let (token, snapshot) = transition.entries.iter().find(|(_, state)| state.item_id == anchor_ship).ok_or_else(unavailable)?;
    let (token, generation) = (*token, snapshot.generation);
    let target = cost.target.clone();
    if world.with(dest, move |s| target.resolve(s, anchor)).await.flatten().is_none() { return Err(unavailable()); }
    let (capacity, tau, amount) = (cost.capacity, cost.tau, cost.capacitor);
    let debit = world.with(source, move |s| crate::services::combat::groups_health::jump_drive::debit(s,
        anchor_ship, generation, token, capacity, tau, amount)).await.flatten()
        .ok_or_else(|| notify_error(infinity_core::messages::ship::JUMP_CAPACITOR))?;
    *payment = Some((anchor_ship, generation, token, debit));
    let snapshots: Vec<_> = transition.entries.iter().map(|(_, state)| state.clone()).collect();
    let reservations: Vec<_> = transition.entries.iter().map(|(token, state)| (state.item_id, *token, state.generation)).collect();
    let facts = transition.facts.clone();
    let publication_travelers = travelers.clone();
    let publication_snapshots = snapshots.clone();
    let publication_facts = facts.clone();
    let receipts = bounties.clone();
    let publication_receipts = receipts.clone();
    let scopes = if source == dest { Vec::new() } else { transition.scopes.clone() };
    let sde = world.sde().clone();
    let sender = members.iter().find(|member| member.expected.character_id == anchor).ok_or_else(unavailable)?.sender.clone();
    let inputs = Arc::new((travelers.clone(), snapshots, facts, occurrences, receipts, cost, sde));
    let cargo = db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
        let inputs = inputs.clone();
        Box::pin(async move {
            let (travelers, snapshots, facts, occurrences, receipts, cost, sde) = inputs.as_ref();
            let mut characters: Vec<_> = travelers.iter().map(|traveler| traveler.expected.character_id).collect();
            characters.sort_unstable();
            for character in characters {
                infinity_storage::dao::characters::selection::lock_character(tx, character).await.map_err(db_err)?;
            }
            // The checkpoint owns the sorted hull/fact-root union. Do not take
            // a partial hull set first and reverse its row-lock order later.
            let written = crate::services::combat::checkpoint_conditions_in(tx, outbox, source, snapshots, facts.as_deref()).await?;
            for traveler in travelers.iter() {
                if !infinity_storage::dao::combat::victim_current(tx, traveler.expected.character_id, traveler.ship, source).await.map_err(db_err)? {
                    return Err(unavailable());
                }
                let state = snapshots.iter().find(|state| state.item_id == traveler.ship).ok_or_else(unavailable)?;
                if state.revision != state.saved_revision && !written.saved(traveler.ship) {
                    return Err(CallError::Internal(anyhow::anyhow!("Conduit condition was not checkpointed")));
                }
            }
            let cargo = cost.spend_in(tx, outbox, sde, anchor, anchor_ship).await?;
            for (traveler, &occurrence) in travelers.iter().zip(occurrences) {
                let character = traveler.expected.character_id;
                let old = infinity_storage::dao::characters::jump_timers::get(tx, character).await.map_err(db_err)?.ok_or_else(unavailable)?;
                jump_drive::write_timers(tx, outbox, character, old, now, cost.distance, traveler.fatigue).await?;
                infinity_storage::dao::characters::clones::end_recloner_arrival(tx, character, traveler.ship).await.map_err(db_err)?;
                infinity_storage::dao::items::ship::position(tx, traveler.ship, dest, traveler.position).await.map_err(db_err)?;
                if source != dest { infinity_storage::dao::characters::ship::location(tx, character, dest, ancestry.0, ancestry.1).await.map_err(db_err)?; }
                if infinity_storage::dao::map_telemetry::append(tx, infinity_storage::dao::map_telemetry::EventSource::JumpOccurrence, occurrence,
                    dest, now, infinity_storage::dao::map_telemetry::EventKind::Jump).await.map_err(db_err)? {
                    infinity_storage::dao::map_telemetry::record_visit(tx, character, dest, now).await.map_err(db_err)?;
                }
                outbox.event_from(crate::db::outbox::SourceKey::new("Jumped", occurrence), crate::lua::events::GameEvent::Jumped {
                    char_id: character, ship_id: traveler.ship, from_system_id: source, to_system_id: dest });
            }
            for receipt in receipts { receipt.write_in(tx).await?; }
            Ok((written, cargo))
        })
    }, |(written, cargo), outbox| async move {
        for receipt in &publication_receipts { let _ = receipt.acknowledge(world).await; }
        acknowledge_facts(world, source, publication_facts, written.clone()).await;
        let mut snapshots = publication_snapshots;
        let mut cargo = Some(cargo);
        for state in &mut snapshots {
            if written.saved(state.item_id) { state.saved_revision = state.revision; }
            if state.item_id == anchor_ship { state.cargo_view = cargo.take().expect("one anchor hull"); }
        }
        publish(world, source, dest, anchor, members, publication_travelers, reservations, snapshots, scopes).await;
        crate::db::outbox::dispatch_sender((), outbox, world, Some(&sender))
    }).await;
    cargo?;
    Ok(travelers.iter().map(|member| Arrival { character: member.expected.character_id, ship: member.ship,
        dest, ancestry, cloak_until, anchor }).collect())
}

async fn publish(world: &World, source: i64, dest: i64, anchor: i64, members: Vec<Member>, travelers: Arc<Vec<Traveler>>,
    reservations: Vec<(i64, u64, u64)>, snapshots: Vec<crate::space::combat::ActorConditionSnapshot>,
    scopes: Vec<(i64, crate::space::combat_facts::boundaries::Boundary)>) {
    let source_travelers = travelers.clone();
    let remove = move |s: &mut System| {
        let valid = source_travelers.iter().all(|member| s.combat_session_current(member.expected.character_id, Some(&member.expected)))
            && reservations.iter().all(|&(ship, token, generation)| s.contains(ship)
                && s.persistent_generation(ship) == Some(generation) && s.combat_membership_generation(ship) == Some(generation)
                && s.combat_phase(ship) == Some(crate::space::combat::CombatPhase::Transition { token }));
        invariant(valid, source, anchor);
        for &(ship, token, _) in &reservations {
            invariant(s.remove_ball(ship).is_some(), source, anchor);
            invariant(s.commit_combat_transition(ship, token), source, anchor);
        }
    };
    let install = move |s: &mut System| {
        let mut snapshots = snapshots;
        let valid = members.iter().all(|member| snapshots.iter().find(|state| state.item_id == member.prepared.ball.id)
            .is_some_and(|state| member.prepared.can_install_transfer(s, state)));
        invariant(valid, source, anchor);
        invariant(s.commit_conduit_scopes(&scopes).is_ok(), source, anchor);
        for member in members {
            let ship = member.prepared.ball.id;
            let index = snapshots.iter().position(|state| state.item_id == ship).expect("validated cohort snapshot");
            let mut state = snapshots.swap_remove(index);
            let loaded = std::mem::take(&mut state.loaded);
            invariant(member.prepared.install_transfer(s, |s, ball| s.add_ship(ball), state,
                crate::space::combat::cargo::TransferSource::Captured), source, anchor);
            let installed = s.combat_membership_generation(ship).is_some_and(|membership|
                s.publish_loaded_absolute(ship, membership, settled_loaded_seeds(s, ship, &loaded)));
            invariant(installed, source, anchor);
        }
    };
    if source == dest {
        invariant(world.with(source, move |s| { remove(s); install(s); }).await.is_some(), source, anchor);
    } else {
        invariant(world.with(source, remove).await.is_some(), source, anchor);
        invariant(world.with(dest, install).await.is_some(), source, anchor);
    }
    for member in travelers.iter() {
        let character = member.expected.character_id;
        crate::services::combat::reset_pilot(world, character, Some((source, member.ship)));
        let mut next = member.expected.clone();
        next.system_id = Some(dest);
        world.replace_online_session(character, Some(&member.expected), Some(next));
    }
}

#[cfg(all(test, any(feature = "tests-ships", feature = "tests-space")))]
#[path = "conduit/tests.rs"]
mod tests;
