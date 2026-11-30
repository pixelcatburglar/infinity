//! First-successful-action settlement for a tactical recloner arrival.
//!
//! A protected capsule's first real accepted navigation, manual lock or
//! manual module operation reserves a concrete prepared operation inside the
//! actor admission, owns a `PendingCombat::ArrivalAction` entry on its own
//! combat record and lets one ordinary durable consume decide: a known commit
//! applies the prepared change in one actor turn and ends the protection, a
//! known rollback releases the reservation without any action or break, and
//! an unknown commit is resolved from the exact receipt by the existing
//! snapshot-period pending wake. The record stays `Live` and the original
//! absolute deadline stays authoritative throughout; no post-effect consume
//! hook or generic action platform exists here.
use std::sync::{Arc, Mutex, Weak, atomic::{AtomicBool, Ordering}};

use tokio::sync::oneshot;

use infinity_storage::dao::characters::clones::{self, ArrivalIdentity, ArrivalKind};
use crate::db::Db;
use infinity_core::poison::lock_or_exit;
use infinity_service::call::{CallError, db_err};
use crate::space::combat::{CombatPhase, PendingCombat};
use crate::space::npc::NpcFuture;
use crate::space::{System, World};

/// What the waiting original call learns once the consume resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resolution {
    /// The receipt consumed and the prepared change applied once.
    Applied,
    /// Rolled back, superseded or obsolete: nothing applied, no break.
    Released,
}

/// The navigation or warp intent a protected command reserved. Applied by the
/// ordered action queue only after the consume commits.
pub(crate) enum PreparedNavigation {
    Command(crate::space::system::navigation::NavigationCommand),
    Warp {
        factor: i64,
        destination: crate::space::system::warp::WarpDestination,
        arrival: Option<crate::space::system::warp_arrival::WarpArrivalId>,
    },
}

/// One concrete prepared first action bound to its pending entry. Not a
/// general action framework: each family carries exactly the data its own
/// commit apply and rollback release need.
pub(crate) enum PreparedArrivalOperation {
    Navigation(PreparedNavigation),
    Lock(crate::services::combat::targeting_charges::locking::PreparedLock),
}

impl PreparedArrivalOperation {
    /// Apply the accepted change inside one actor turn after a known commit.
    /// There is no fresh game-rule refusal branch after durable acceptance.
    fn apply(self, s: &mut System, ship: i64) {
        match self {
            Self::Navigation(PreparedNavigation::Command(command)) => {
                s.drop_jump_cloak(ship);
                s.command(ship, move |ball, stamp, s| command.apply(ball, stamp, s));
            }
            Self::Navigation(PreparedNavigation::Warp { factor, destination, arrival }) => {
                s.drop_jump_cloak(ship);
                s.queue_warp(ship, factor, destination, arrival);
            }
            Self::Lock(prepared) => prepared.apply(s, ship),
        }
    }
    /// Release the reservation without applying it. A navigation command
    /// reserves nothing; a queued warp arrival is released; a lock removes
    /// only its own pending attempt.
    fn release(self, s: &mut System, _ship: i64) {
        match self {
            Self::Navigation(PreparedNavigation::Warp { arrival: Some(id), .. }) => {
                s.release_warp_arrival(id);
            }
            Self::Lock(prepared) => prepared.cancel(),
            Self::Navigation(PreparedNavigation::Command(_) | PreparedNavigation::Warp { arrival: None, .. }) => {}
        }
    }
}

/// The shared state of one pending first action: the exact receipt it
/// consumes, the token fencing it to its combat record, the prepared
/// operation and the optional waiter the original call left.
pub(crate) struct ArrivalAction {
    pub(crate) ship: i64,
    pub(crate) system: i64,
    pub(crate) character: i64,
    pub(crate) identity: ArrivalIdentity,
    /// The original absolute protection deadline checked by the consume;
    /// never rewritten by pending work, retries or reconnects.
    pub(crate) deadline: i64,
    pub(crate) token: u64,
    /// The record's combat membership generation when the entry was stored.
    pub(crate) generation: u64,
    db: Db,
    world: Weak<World>,
    operation: Mutex<Option<PreparedArrivalOperation>>,
    reply: Mutex<Option<oneshot::Sender<Result<Resolution, CallError>>>>,
}

impl ArrivalAction {
    /// The durable action token as the positive i64 the receipt requires.
    pub(crate) fn action_token(&self) -> i64 { self.token as i64 }

    /// Attach the one-shot completion the original call waits on.
    pub(crate) fn set_reply(&self, reply: oneshot::Sender<Result<Resolution, CallError>>) {
        *lock_or_exit(self.reply.lock()) = Some(reply);
    }

    /// Deliver the one result the original caller is waiting for. A missing
    /// waiter means the caller already left; the result is not retried.
    pub(crate) fn finish(&self, result: Result<Resolution, CallError>) {
        if let Some(reply) = lock_or_exit(self.reply.lock()).take() { let _ = reply.send(result); }
    }
}

impl System {
    /// Reserve one protected first action on this ship's live combat record
    /// and bind it to the exact current arrival receipt. `None` when the ship
    /// is not a live protected capsule or another action is already in flight.
    /// The caller enqueues the consume worker in the same actor turn; a failed
    /// enqueue must release the reservation via `rollback_arrival_action`.
    pub(crate) fn begin_arrival_action(&mut self, ship: i64, operation: PreparedArrivalOperation) -> Option<Arc<ArrivalAction>> {
        if !self.recloning_protected(ship, infinity_core::time::filetime_now()) { return None; }
        let arrival = self.recloners.arrivals.get(&ship)?;
        let ArrivalKind::Recloner { protection_until, consumed: false, .. } = arrival.kind else { return None; };
        let db = self.snapshot_context.as_ref()?.db.clone();
        let identity = ArrivalIdentity {
            character: arrival.character_id, capsule: arrival.capsule_id,
            source_capsule: arrival.source_capsule_id, created_at: arrival.created_at,
        };
        let record = self.actor_combat.get_mut(&ship)?;
        if !matches!(record.phase, CombatPhase::Live) || record.pending.is_some() { return None; }
        let token = crate::space::targeting::next_generation();
        if i64::try_from(token).is_err() || token as i64 <= 0 { return None; }
        let generation = record.membership_generation;
        let action = Arc::new(ArrivalAction {
            ship, system: self.id, character: arrival.character_id, identity,
            deadline: protection_until, token, generation, db,
            world: self.world.clone(),
            operation: Mutex::new(Some(operation)),
            reply: Mutex::new(None),
        });
        let callback = resolve_callback(&action);
        record.pending = Some(PendingCombat::ArrivalAction { token, generation, callback, in_flight: true });
        Some(action)
    }


    /// Known commit: the owned pending entry and the memory receipt close
    /// together, then the prepared change applies. False when the incarnation
    /// already changed; the caller then runs the release path instead.
    pub(crate) fn apply_arrival_action(&mut self, action: &Arc<ArrivalAction>) -> bool {
        let Some(record) = self.actor_combat.get_mut(&action.ship) else { return false };
        let owned = record.membership_generation == action.generation
            && matches!(&record.pending, Some(PendingCombat::ArrivalAction { token, generation, .. })
                if *token == action.token && *generation == action.generation);
        if !owned { return false; }
        record.pending = None;
        self.recloners.arrivals.remove(&action.ship);
        let Some(operation) = lock_or_exit(action.operation.lock()).take() else { return true };
        operation.apply(self, action.ship);
        true
    }

    /// Known rollback or superseded receipt: the pending entry closes, the
    /// reserved operation is released and the memory receipt keeps its
    /// original deadline; nothing applied, no protection break.
    pub(crate) fn rollback_arrival_action(&mut self, action: &Arc<ArrivalAction>) -> bool {
        let released = self.actor_combat.get_mut(&action.ship).is_some_and(|record| {
            let owned = matches!(&record.pending, Some(PendingCombat::ArrivalAction { token, generation, .. })
                if *token == action.token && *generation == action.generation);
            if owned { record.pending = None; }
            owned
        });
        if let Some(operation) = lock_or_exit(action.operation.lock()).take() {
            operation.release(self, action.ship);
        }
        released
    }

    /// Drop only the pending entry: the receipt is already absent or belongs
    /// to a different action, so this incarnation is simply obsolete.
    pub(crate) fn drop_arrival_pending(&mut self, action: &Arc<ArrivalAction>) -> bool {
        self.actor_combat.get_mut(&action.ship).is_some_and(|record| {
            let owned = matches!(&record.pending, Some(PendingCombat::ArrivalAction { token, generation, .. })
                if *token == action.token && *generation == action.generation);
            if owned { record.pending = None; }
            owned
        })
    }
}

/// The consume worker owned by one pending entry: lock the character, then
/// guardedly record this exact action token once. A queue receipt or a
/// dropped RPC response never reaches this durable boundary.
pub(crate) fn consume(action: Arc<ArrivalAction>) -> NpcFuture {
    Box::pin(async move {
        let Some(world) = action.world.upgrade() else {
            action.finish(Err(CallError::Internal(anyhow::anyhow!("world retired before arrival consume"))));
            return;
        };
        let identity = action.identity;
        let (character, system, deadline, token) = (action.character, action.system, action.deadline, action.action_token());
        let committed = Arc::new(AtomicBool::new(false));
        let settled = committed.clone();
        let result = action.db.transaction(
            move |tx, _: &mut ()| {
                let committed = committed.clone();
                Box::pin(async move {
                    clones::lock_character(tx, character).await.map_err(db_err)?;
                    let consumed = clones::consume_arrival(tx, identity, system, deadline, token).await.map_err(db_err)?;
                    committed.store(true, Ordering::Release);
                    Ok(consumed)
                })
            },
            |consumed, _| async move { Ok::<bool, CallError>(consumed) },
        ).await;
        match result {
            Ok(true) => {
                let applied = world.with(action.system, {
                    let action = action.clone();
                    move |s| s.apply_arrival_action(&action)
                }).await.unwrap_or(false);
                if applied {
                    action.finish(Ok(Resolution::Applied));
                } else {
                    release_consumed(action, &world).await;
                }
            }
            Ok(false) => release_consumed(action, &world).await,
            Err(_) if settled.load(Ordering::Acquire) => {
                // Unknown commit outcome: keep the entry and hand its in-flight
                // claim back so the next snapshot-period wake resolves the
                // exact receipt. No Home fallback, no timeout rollback.
                world.with(action.system, {
                    let action = action.clone();
                    move |s| s.release_pending_combat(action.ship, action.token, action.generation)
                }).await;
            }
            Err(error) => {
                release_consumed(action.clone(), &world).await;
                action.finish(Err(error));
            }
        }
    })
}

/// The receipt no longer matches this action, or the pending entry already
/// died with its incarnation: release the reservation and complete released.
async fn release_consumed(action: Arc<ArrivalAction>, world: &Arc<World>) {
    world.with(action.system, {
        let action = action.clone();
        move |s| s.rollback_arrival_action(&action)
    }).await;
    action.finish(Ok(Resolution::Released));
}

/// Resolve an unknown commit once from the exact receipt under the row fence.
/// A matching consumed token applies once; the unchanged exact unconsumed row
/// is a known rollback; an absent or replaced row is obsolete; a read error
/// stays unresolved for the next snapshot-period retry.
fn resolve_callback(action: &Arc<ArrivalAction>) -> Arc<dyn Fn() -> NpcFuture + Send + Sync> {
    let action = Arc::clone(action);
    Arc::new(move || {
        let action = Arc::clone(&action);
        Box::pin(async move {
            let Some(world) = action.world.upgrade() else { return };
            let identity = action.identity;
            let row = action.db.transaction(
                move |tx, _: &mut ()| Box::pin(async move {
                    clones::lock_character(tx, identity.character).await.map_err(db_err)?;
                    clones::arrival_by_identity(tx, identity).await.map_err(db_err)
                }),
                |row, _| async move { Ok::<_, CallError>(row) },
            ).await;
            match row {
                Ok(Some(row)) => match row.kind {
                    ArrivalKind::Recloner { consumed: true, action: Some(token), .. } if token == action.action_token() => {
                        let applied = world.with(action.system, {
                            let action = action.clone();
                            move |s| s.apply_arrival_action(&action)
                        }).await.unwrap_or(false);
                        if applied { action.finish(Ok(Resolution::Applied)); }
                        else { release_consumed(action, &world).await; }
                    }
                    ArrivalKind::Recloner { consumed: false, .. } => {
                        release_consumed(action, &world).await;
                    }
                    _ => {
                        release_obsolete(action, &world).await;
                    }
                },
                Ok(None) => release_obsolete(action, &world).await,
                Err(_) => {
                    world.with(action.system, {
                        let action = action.clone();
                        move |s| s.release_pending_combat(action.ship, action.token, action.generation)
                    }).await;
                }
            }
        }) as NpcFuture
    })
}

/// The receipt is absent or bound to another action: the old incarnation is
/// obsolete, the pending entry closes and nothing applies.
async fn release_obsolete(action: Arc<ArrivalAction>, world: &Arc<World>) {
    world.with(action.system, {
        let action = action.clone();
        move |s| {
            s.drop_arrival_pending(&action);
            if let Some(operation) = lock_or_exit(action.operation.lock()).take() {
                operation.release(s, action.ship);
            }
        }
    }).await;
    action.finish(Ok(Resolution::Released));
}
