//! Character security publication and the rare law fence.
//!
//! A security writer takes the character's existing publication gate, reserves
//! one odd scalar version and marks the shared fact unresolved before any
//! update. The confirmed value is stored only after the transaction that
//! returned it has committed and released its row locks. A rare war,
//! corporation, alliance or deletion root takes the world fence and every
//! affected actor's acknowledgement before its business transaction, then
//! installs the committed inputs only after that transaction releases its
//! locks. Neither path polls, caches an owner pair or takes a second global
//! combat lock.

use std::sync::Arc;

use std::future::Future;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

use crate::db::Db;
use infinity_service::call::{db_err, CallError};
use crate::space::combat::law::{HeldClaim, LawInputs, OwnerKind, SecurityFact};
use crate::space::World;

use super::{state, Publication};

/// The one rare-publication fence. It stores nothing: cold loads hold a read
/// guard across their law reads and actor registration, and a rare mutation
/// holds the write guard from its acknowledgements through installation.
pub(crate) fn fence(world: &World) -> Arc<RwLock<()>> { world.law_fence() }

/// Run one rare mutation body in an owned task.
///
/// The acknowledged claims, the business transaction, the `AfterCommit` latch
/// and its proof all live inside this task, so dropping the RPC waiter cannot
/// cancel a committed mutation or lose a held claim. The body captures only
/// copied request data and cloned handles; anything that needs the client
/// (notifications, replies) runs in the caller after this returns.
pub(crate) async fn owned<T, E>(body: impl Future<Output = Result<T, E>> + Send + 'static) -> Result<T, E>
where
    T: Send + 'static,
    E: From<anyhow::Error> + Send + 'static,
{
    match tokio::spawn(body).await {
        Ok(result) => result,
        Err(error) => Err(E::from(anyhow::anyhow!("rare law mutation task failed: {error}"))),
    }
}

mod owner;
/// Proof that the caller holds this character's publication gate. The
/// transaction may carry it; it does not publish. The owner stores the
/// returned value after the transaction releases its row locks.
#[derive(Clone)]
pub(crate) struct SecurityWrite {
    fact: Arc<SecurityFact>,
}

pub(crate) struct SecurityOwner {
    _gate: tokio::sync::OwnedMutexGuard<Publication>,
    fact: Arc<SecurityFact>,
    odd: u64,
    proved: bool,
}
pub(crate) struct CrimeCommit {
    owner: Option<SecurityOwner>,
    value: f64,
    kind: Claim,
    committed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    committed_new: std::sync::Arc<std::sync::atomic::AtomicBool>,
    published: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl CrimeCommit {
    pub(crate) fn publish(mut self) {
        let Some(owner) = self.owner.take() else { self.committed.store(false, std::sync::atomic::Ordering::SeqCst); return; };
        self.committed.store(true, std::sync::atomic::Ordering::SeqCst);
        self.committed_new.store(matches!(self.kind, Claim::New), std::sync::atomic::Ordering::SeqCst);
        self.published.store(owner.publish(self.value), std::sync::atomic::Ordering::SeqCst);
    }
}
fn fill_commit(latch: &std::sync::Mutex<Option<CrimeCommit>>, value: f64, kind: Claim) -> Result<(), CallError> {
    let mut guard = infinity_core::poison::lock_or_exit(latch.lock());
    let commit = guard.as_mut().ok_or_else(unavailable)?;
    commit.value = value;
    commit.kind = kind;
    Ok(())
}

fn unavailable() -> CallError {
    infinity_service::call::notify_error(infinity_core::messages::crimewatch::SAFETY_UNAVAILABLE)
}

/// What a rare mutation does with its acknowledged records after the
/// transaction returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Disposition {
    /// The attempt is known to have written nothing: put the prior inputs back.
    Restored,
    /// The attempt committed or may have written: prove the current law with
    /// one fenced transaction before installing anything.
    Proved,
}

/// One claim's fenced proof result. A missing identity is typed unavailable
/// for that record; it is not a database failure and cannot abort the others.
enum Proof {
    Current(LawInputs),
    Unavailable,
}

/// The typed refusal used for an identity that cannot be proved. It is the
/// only error the proof treats as a per-claim unavailability; every other
/// error aborts the single proof transaction.
fn is_unavailable(error: &CallError) -> bool {
    matches!(error, CallError::User { msg, dict } if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY && dict.len() == 1 && dict[0].0 == "notify" && dict[0].1.as_text().as_deref() == Some(infinity_core::messages::crimewatch::SAFETY_UNAVAILABLE))
}

/// A generic `Err` result is not proof that nothing was written; only an
/// attempt that never reached a persistent statement may restore its prior
/// inputs. A committed attempt always proves, even when post-commit dispatch
/// reported an error.
pub(crate) fn disposition(committed: bool, written: bool) -> Disposition {
    if !committed && !written { Disposition::Restored } else { Disposition::Proved }
}

fn gate_of(character: i64) -> Arc<tokio::sync::Mutex<Publication>> {
    let mut pilots = state();
    let pilot = pilots.pilots.entry(character).or_default();
    pilot.publication_gate.get_or_init(|| Arc::new(tokio::sync::Mutex::new(Publication::default()))).clone()
}

/// Read fence held from the law reads through actor registration.
pub(crate) struct LawCold {
    _guard: OwnedRwLockReadGuard<()>,
}

impl LawCold {
    pub(crate) async fn acquire(world: &World) -> Self {
        Self { _guard: fence(world).read_owned().await }
    }
}


pub(crate) struct LawReceipt {
    _fence: OwnedRwLockWriteGuard<()>,
    claims: Vec<(HeldClaim, LawInputs)>,
    token: u64,
    /// Commit and real-write state of the attempt. The outbox's synchronous
    /// `AfterCommit` marks commit after COMMIT released the row locks; the
    /// operation marks a write immediately before its first persistent
    /// statement.
    attempt: Arc<crate::space::combat::law::LawAttempt>,
    /// Owner of the acknowledged records, so a cancelled waiter can still
    /// release them from an owned task instead of leaking `Held` slots.
    owner: Option<Arc<World>>,
    closed: bool,
}

impl LawReceipt {
    /// Register this in the transaction outbox. The outbox marks it committed
    /// inside the runner's synchronous `AfterCommit`.
    pub(crate) fn attempt(&self) -> Arc<crate::space::combat::law::LawAttempt> { self.attempt.clone() }

    pub(crate) fn committed(&self) -> bool { self.attempt.committed() }

    /// Whether the operation had issued a persistent statement.
    pub(crate) fn written(&self) -> bool { self.attempt.written() }

    /// Put the exact prior inputs back. Only a disposition that is known to
    /// have changed nothing may use this; any transaction that may have
    /// written must be proved instead. A record whose exact token/membership
    /// no longer matches is reported, never silently treated as restored.
    pub(crate) async fn restore(mut self, world: &World) -> bool {
        let token = self.token;
        let claims = std::mem::take(&mut self.claims);
        let mut restored = true;
        for (claim, inputs) in claims {
            let accepted = world.with(claim.system, move |system| {
                system.restore_law(claim.item, claim.membership, token, inputs)
            }).await == Some(true);
            restored &= accepted;
        }
        if !restored { tracing::warn!(target: "infinity_server::services::crimewatch::law", token, "rare law restore refused a changed record; its owner already advanced"); }
        self.closed = true;
        restored
    }

    /// Install one committed result on every acknowledged record. The caller
    /// has already left the database transaction, so no row lock is held here.
    /// Each record keeps its own owner; only the war intervals are replaced.
    /// A record whose install is refused is abandoned to `Unavailable`: it is
    /// never left silently `Held` and never reported as installed.
    pub(crate) async fn install(mut self, world: &World, wars: Vec<crate::space::combat::law::WarInterval>) -> bool {
        let token = self.token;
        let claims = std::mem::take(&mut self.claims);
        let mut installed = true;
        for (claim, mut inputs) in claims {
            inputs.wars = wars.clone();
            let refused = world.with(claim.system, move |system| {
                system.install_committed_law(claim.item, claim.membership, claim.incarnation, token, inputs)
            }).await != Some(true);
            if refused {
                let _ = world.with(claim.system, move |system| system.abandon_law(claim.item, claim.membership, claim.token)).await;
                tracing::warn!(target: "infinity_server::services::crimewatch::law", token, item = claim.item, "rare law install refused; record sealed unavailable");
            }
            installed &= !refused;
        }
        self.closed = true;
        installed
    }

    /// Replace each acknowledged record from its prior inputs. The caller has
    /// left the database transaction. `change` runs outside the actor. A
    /// refused install is sealed unavailable and reported.
    pub(crate) async fn rebind(mut self, world: &World, change: impl Fn(&crate::space::combat::law::HeldClaim, crate::space::combat::law::LawInputs) -> crate::space::combat::law::LawInputs) -> bool {
        let token = self.token;
        let claims = std::mem::take(&mut self.claims);
        let mut installed = true;
        for (claim, prior) in claims {
            let inputs = change(&claim, prior);
            let refused = world.with(claim.system, move |system| {
                system.install_committed_law(claim.item, claim.membership, claim.incarnation, token, inputs)
            }).await != Some(true);
            if refused {
                let _ = world.with(claim.system, move |system| system.abandon_law(claim.item, claim.membership, claim.token)).await;
                tracing::warn!(target: "infinity_server::services::crimewatch::law", token, item = claim.item, "rare law rebind refused; record sealed unavailable");
            }
            installed &= !refused;
        }
        self.closed = true;
        installed
    }

    /// The transaction may have written. A committed attempt proves the
    /// current law; an uncommitted attempt that never reached a write restores
    /// its prior inputs instead.
    ///
    /// The proof is exactly one transaction that takes the canonical admission
    /// fences for every held identity before reading, finishes, and releases
    /// its row locks. Only then are the proved inputs installed on the actors.
    /// It never replays the business mutation.
    pub(crate) async fn prove(mut self, db: &Db, world: &World) -> bool {
        if disposition(self.committed(), self.written()) == Disposition::Restored {
            self.restore(world).await;
            return true;
        }
        let claims = std::mem::take(&mut self.claims);
        self.closed = true;
        let token = self.token;
        let mut characters = Vec::new();
        let mut corporations = Vec::new();
        let mut alliances = Vec::new();
        for (_, prior) in &claims {
            match &prior.owner {
                OwnerKind::Character { character, corporation, alliance, .. } => {
                    characters.push(*character);
                    corporations.push(*corporation);
                    alliances.extend(alliance.iter().copied());
                }
                OwnerKind::Historical { character } => characters.push(*character),
                OwnerKind::PlayerCorporation { corporation, alliance, .. } => {
                    corporations.push(*corporation);
                    alliances.extend(alliance.iter().copied());
                }
                OwnerKind::Npc { .. } | OwnerKind::Unowned => {}
            }
        }
        for ids in [&mut characters, &mut corporations, &mut alliances] {
            ids.sort_unstable();
            ids.dedup();
        }
        // Anchor every war owner this proof may read, in the same canonical
        // order the war roots use, before the admission fences. Holding the
        // rare write fence excludes other rare mutations, but the anchors are
        // still what makes a possibly-uncommitted war transaction wait here.
        let mut anchors: Vec<i64> = characters.iter().copied().chain(corporations.iter().copied()).chain(alliances.iter().copied()).collect();
        anchors.retain(|id| *id > 0);
        anchors.sort_unstable();
        anchors.dedup();
        let proved = db.transaction(|tx, _: &mut ()| {
            let priors: Vec<LawInputs> = claims.iter().map(|(_, prior)| prior.clone()).collect();
            let (characters, corporations, alliances, anchors) =
                (characters.clone(), corporations.clone(), alliances.clone(), anchors.clone());
            Box::pin(async move {
                infinity_storage::dao::wars::lock_owners(tx, &anchors).await.map_err(db_err)?;
                if !infinity_storage::dao::corporations::registry::lock_admission(tx, &alliances, &corporations, &characters).await.map_err(db_err)? {
                    // An inconsistent admission set cannot be revalidated; the
                    // proof fails as a whole rather than reporting success.
                    return Err(unavailable());
                }
                let mut out = Vec::with_capacity(priors.len());
                // A missing identity is typed unavailable for that claim; a
                // database error aborts this single transaction.
                for prior in &priors {
                    out.push(match prove_inputs(tx, prior).await {
                        Ok(inputs) => Proof::Current(inputs),
                        Err(error) if is_unavailable(&error) => Proof::Unavailable,
                        Err(error) => return Err(error),
                    });
                }
                Ok(out)
            })
        }, |value, ()| async move { Ok::<Vec<Proof>, CallError>(value) }).await;
        let proved = match proved {
            Ok(proved) => proved,
            Err(error) => {
                tracing::warn!(target: "infinity_server::services::crimewatch::law", token, error = ?error, "rare law proof transaction failed");
                for (claim, _) in claims {
                    let _ = world.with(claim.system, move |system| system.abandon_law(claim.item, claim.membership, claim.token)).await;
                }
                return false;
            }
        };
        let mut installed = true;
        for ((claim, _), evidence) in claims.into_iter().zip(proved) {
            let accepted = match evidence {
                Proof::Current(inputs) => world.with(claim.system, move |system| {
                    system.install_committed_law(claim.item, claim.membership, claim.incarnation, token, inputs)
                }).await == Some(true),
                Proof::Unavailable => {
                    let _ = world.with(claim.system, move |system| system.abandon_law(claim.item, claim.membership, claim.token)).await;
                    false
                }
            };
            installed &= accepted;
        }
        installed
    }
}

impl Drop for LawReceipt {
    /// A cancelled waiter must not leak `Held` slots. The receipt owns an
    /// `Arc<World>`, so the remaining claims are resolved in an owned task:
    /// every record is sealed `Unavailable` (never stale law, never a claim
    /// that some later reader would treat as current). A missing actor answer
    /// is not retirement; if the actor is gone its record is gone with it.
    fn drop(&mut self) {
        if self.closed || self.claims.is_empty() { return; }
        let claims = std::mem::take(&mut self.claims);
        let token = self.token;
        let written = self.written();
        let Some(world) = self.owner.take() else {
            tracing::warn!(target: "infinity_server::services::crimewatch::law", token, held = claims.len(), "rare law receipt dropped without an owner; records left held");
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            tracing::warn!(target: "infinity_server::services::crimewatch::law", token, written, held = claims.len(), "rare law receipt dropped outside a runtime; records left held");
            return;
        };
        handle.spawn(seal_claims(world, token, written, claims));
    }
}

/// Seal every still-held claim. This is the exact owned cleanup a cancelled
/// waiter performs; callers that can await it (the owned roots, or a test
/// observing cancellation) use [`LawReceipt::cancel`] instead of dropping.
async fn seal_claims(world: std::sync::Arc<World>, token: u64, written: bool, claims: Vec<(crate::space::combat::law::HeldClaim, crate::space::combat::law::LawInputs)>) {
    for (claim, _) in claims {
        let _ = world.with(claim.system, move |system| {
            system.abandon_law(claim.item, claim.membership, claim.token)
        }).await;
    }
    tracing::warn!(target: "infinity_server::services::crimewatch::law", token, written, "rare law receipt dropped before installation; acknowledged records sealed unavailable");
}

/// Acknowledge every running actor before a rare mutation opens its
/// transaction. A missing answer refuses: a stopped handle is not proof
/// that the actor can no longer admit.
pub(crate) async fn acknowledge(world: &World, token: u64, scope: &crate::space::combat::law::LawScope) -> Result<LawReceipt, CallError> {
    let guard = fence(world).write_owned().await;
    let handles = world.running_handles();
    let mut claims: Vec<(crate::space::combat::law::HeldClaim, crate::space::combat::law::LawInputs)> = Vec::new();
    for (system, _) in handles {
        let scope = scope.clone();
        let Some(held) = world.with(system, move |actor| actor.hold_law(token, &scope)).await else {
            let mut refused = 0usize;
            for (claim, inputs) in claims {
                if world.with(claim.system, move |actor| actor.restore_law(claim.item, claim.membership, claim.token, inputs)).await != Some(true) {
                    refused += 1;
                }
            }
            if refused > 0 {
                tracing::warn!(target: "infinity_server::services::crimewatch::law", token, refused, "rare law partial acknowledgement could not restore every record; they were never held by this attempt");
            }
            return Err(unavailable());
        };
        claims.extend(held);
    }
    Ok(LawReceipt {
        _fence: guard, claims, token,
        attempt: crate::space::combat::law::LawAttempt::new(),
        owner: world.shared(),
        closed: false,
    })
}

/// One corporation row's alliance and friendly-fire legality from a single
/// read: an NPC corporation carries neither; a missing or deleted player
/// corporation stays Unavailable rather than inventing a flag.
async fn proved_corp(ex: &(impl infinity_storage::Executor + ?Sized), corporation: i64) -> Result<(Option<i64>, infinity_storage::dao::corporations::aggression::Settings), CallError> {
    if !infinity_service::corporation::is_player_corp(corporation) { return Ok((None, Default::default())); }
    let Some(row) = infinity_storage::dao::corporations::registry::corporation(ex, corporation).await.map_err(db_err)?.filter(|row| !row.deleted) else { return Err(unavailable()); };
    let settings = infinity_storage::dao::corporations::aggression::get(ex, corporation).await.map_err(db_err)?.ok_or_else(unavailable)?;
    Ok((row.alliance_id, settings))
}

/// Re-read one held hull's owner facts inside the proof transaction. The
/// character's resident scalar is kept: the proof reads the canonical row, it
/// does not reattach a publication.
async fn prove_inputs(
    ex: &(impl infinity_storage::Executor + ?Sized),
    prior: &LawInputs,
) -> Result<LawInputs, CallError> {
    let owner = match &prior.owner {
        OwnerKind::Character { character, security, .. } => {
            match infinity_storage::dao::characters::crimewatch::security(ex, *character).await.map_err(db_err)? {
                Some((value, deleted)) if value.is_finite() => {
                    if deleted {
                        OwnerKind::Historical { character: *character }
                    } else {
                        let corporation = infinity_storage::dao::corporations::registry::character_corp(ex, *character).await.map_err(db_err)?.ok_or_else(unavailable)?;
                        let (alliance, friendly_fire) = proved_corp(ex, corporation).await?;
                        OwnerKind::Character { character: *character, corporation, alliance, friendly_fire, security: security.clone() }
                    }
                }
                _ => return Err(unavailable()),
            }
        }
        OwnerKind::Historical { character } => OwnerKind::Historical { character: *character },
        OwnerKind::PlayerCorporation { corporation, .. } => {
            if !infinity_service::corporation::is_player_corp(*corporation) { return Err(unavailable()); }
            let (alliance, friendly_fire) = proved_corp(ex, *corporation).await?;
            OwnerKind::PlayerCorporation { corporation: *corporation, alliance, friendly_fire }
        }
        OwnerKind::Npc { corporation, component } => OwnerKind::Npc { corporation: *corporation, component: *component },
        OwnerKind::Unowned => OwnerKind::Unowned,
    };
    let wars = wars_of(ex, &owner).await?;
    Ok(LawInputs { owner, wars })
}

async fn wars_of(ex: &(impl infinity_storage::Executor + ?Sized), owner: &OwnerKind) -> Result<Vec<crate::space::combat::law::WarInterval>, CallError> {
    wars_by_subjects(ex, &owner_subjects(owner)).await
}

/// Every owner id a hull's law depends on, already filtered to positive ids.
fn owner_subjects(owner: &OwnerKind) -> Vec<i64> {
    let mut subjects = match owner {
        OwnerKind::Character { character, corporation, alliance, .. } => {
            let mut ids = vec![*character, *corporation];
            if let Some(id) = alliance { ids.push(*id); }
            ids
        }
        OwnerKind::PlayerCorporation { corporation, alliance, .. } => {
            let mut ids = vec![*corporation];
            if let Some(id) = alliance { ids.push(*id); }
            ids
        }
        OwnerKind::Historical { character } => vec![*character],
        OwnerKind::Npc { .. } | OwnerKind::Unowned => Vec::new(),
    };
    subjects.retain(|id| *id > 0);
    subjects.sort_unstable();
    subjects.dedup();
    subjects
}

pub(crate) async fn wars_by_subjects(ex: &(impl infinity_storage::Executor + ?Sized), subjects: &[i64]) -> Result<Vec<crate::space::combat::law::WarInterval>, CallError> {
    if subjects.is_empty() { return Ok(Vec::new()); }
    Ok(infinity_storage::dao::wars::by_owners(ex, subjects).await.map_err(db_err)?.into_iter()
        .filter(|war| !matches!(war.state, infinity_storage::dao::wars::State::Ended))
        .map(|war| crate::space::combat::law::WarInterval {
            war_id: war.war_id, declared_by: war.declared_by, against: war.against,
            starts_at: war.starts_at, finishes_at: war.finishes_at,
        }).collect())
}

/// Confirmed legal inputs for one hull, read under the canonical database
/// fences. The caller holds the cold read fence. A character hull also takes
/// the character publication gate first, so the scalar read by the fenced
/// transaction is published under the same gate a live writer uses; the
/// transaction then waits on the same war-owner anchors and admission rows a
/// rare mutation uses and re-reads every fact before use. It can therefore
/// never install law from before a transaction that had not yet committed.
/// Identity is decided from the character, player-corporation, or startup
/// NPC-corporation row; a caller-supplied affiliation is never used.
pub(crate) async fn cold_inputs(world: &crate::space::World, sde: &infinity_sde::Sde, owner: i64, ship_type: i32) -> Result<LawInputs, CallError> {
    let db = world.db();
    if owner == infinity_core::consts::OWNER_UNOWNED {
        return Ok(LawInputs { owner: OwnerKind::Unowned, wars: Vec::new() });
    }
    if sde.npc_corporations.get(owner).is_some() {
        return Ok(LawInputs {
            owner: OwnerKind::Npc {
                corporation: owner,
                component: sde.crimewatch.get(ship_type).map(|component| crate::space::combat::law::NpcComponent {
                    enforce_suspect: component.enforce_suspect, enforce_criminal: component.enforce_criminal,
                }),
            },
            wars: Vec::new(),
        });
    }
    // Classification only; every fact below is re-read inside the fence.
    if infinity_storage::dao::characters::crimewatch::security(db, owner).await.map_err(db_err)?.is_some() {
        // Gate before the database transaction: the scalar is reserved, read
        // under the fence, and stored under the same guard a writer holds.
        let guard = SecurityOwner::acquire(owner).await?;
        let read = db.transaction(|tx, _: &mut ()| {
            Box::pin(async move {
                let (_, deleted) = infinity_storage::dao::characters::crimewatch::security(tx, owner).await.map_err(db_err)?
                    .filter(|(value, _)| value.is_finite())
                    .ok_or_else(unavailable)?;
                let corporation = if deleted { 0 } else { infinity_storage::dao::corporations::registry::character_corp(tx, owner).await.map_err(db_err)?.ok_or_else(unavailable)? };
                let mut anchors = vec![owner, corporation];
                anchors.extend(if deleted { None } else { proved_corp(tx, corporation).await?.0 });
                anchors.retain(|id| *id > 0);
                anchors.sort_unstable();
                anchors.dedup();
                infinity_storage::dao::wars::lock_owners(tx, &anchors).await.map_err(db_err)?;
                let corporations = if corporation > 0 { vec![corporation] } else { Vec::new() };
                if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &corporations, &[owner]).await.map_err(db_err)? {
                    return Err(unavailable());
                }
                // Revalidate the same facts after the fences were taken.
                let (again, deleted_again) = infinity_storage::dao::characters::crimewatch::security(tx, owner).await.map_err(db_err)?
                    .filter(|(value, _)| value.is_finite())
                    .ok_or_else(unavailable)?;
                let corporation_again = if deleted_again { 0 } else { infinity_storage::dao::corporations::registry::character_corp(tx, owner).await.map_err(db_err)?.ok_or_else(unavailable)? };
                if deleted_again != deleted || corporation_again != corporation { return Err(unavailable()); }
                let (owner_kind, subjects) = if deleted_again {
                    (OwnerKind::Historical { character: owner }, vec![owner])
                } else {
                    let (alliance, friendly_fire) = proved_corp(tx, corporation_again).await?;
                    let mut subjects = vec![owner, corporation_again];
                    subjects.extend(alliance);
                    subjects.retain(|id| *id > 0);
                    subjects.sort_unstable();
                    subjects.dedup();
                    (OwnerKind::Character { character: owner, corporation: corporation_again, alliance, friendly_fire, security: SecurityFact::new(owner) }, subjects)
                };
                let wars = wars_by_subjects(tx, &subjects).await?;
                Ok::<(f64, OwnerKind, Vec<crate::space::combat::law::WarInterval>), CallError>((again, owner_kind, wars))
            })
        }, |value, ()| async move { Ok::<(f64, OwnerKind, Vec<crate::space::combat::law::WarInterval>), CallError>(value) }).await;
        let (value, mut owner_kind, wars) = read?;
        let fact = guard.fact();
        let mut retained = Vec::new();
        for (system, _) in world.running_handles() {
            let Some(receipts) = world.with(system, move |s| s.retained_crimes_for_owner(owner)).await else { return Err(unavailable()); };
            retained.extend(receipts.into_iter().map(|attempt| (system, attempt)));
        }
        for (system, attempt) in retained {
            if attempt.resolved() { continue; }
            let disposition = prove_receipt(world.db(), owner, attempt.event()).await;
            if !attempt.resolved() && disposition == CrimeDisposition::Unknown { return Err(unavailable()); }
            let key = attempt.key().to_owned();
            let event = attempt.event().clone();
            let acked = world.with(system, move |s| s.finish_retained_crime(owner, &key, &event, disposition)).await;
            if acked.is_none() { return Err(unavailable()); }
        }
        if !guard.publish(value) { return Err(unavailable()); }
        if let OwnerKind::Character { security, .. } = &mut owner_kind { *security = fact; }
        return Ok(LawInputs { owner: owner_kind, wars });
    }
    if !infinity_service::corporation::is_player_corp(owner) { return Err(unavailable()); }
    db.transaction(|tx, _: &mut ()| {
        Box::pin(async move {
            let before = infinity_storage::dao::corporations::registry::corporation(tx, owner).await.map_err(db_err)?
                .filter(|row| !row.deleted).ok_or_else(unavailable)?;
            let mut anchors = vec![owner];
            anchors.extend(before.alliance_id);
            anchors.sort_unstable();
            anchors.dedup();
            infinity_storage::dao::wars::lock_owners(tx, &anchors).await.map_err(db_err)?;
            if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[owner], &[]).await.map_err(db_err)? {
                return Err(unavailable());
            }
            let row = infinity_storage::dao::corporations::registry::corporation(tx, owner).await.map_err(db_err)?
                .filter(|row| !row.deleted).ok_or_else(unavailable)?;
            if row.alliance_id != before.alliance_id || row.friendly_fire != before.friendly_fire { return Err(unavailable()); }
            let (_, friendly_fire) = proved_corp(tx, owner).await?;
            let owner = OwnerKind::PlayerCorporation { corporation: owner, alliance: row.alliance_id, friendly_fire };
            let wars = wars_by_subjects(tx, &owner_subjects(&owner)).await?;
            Ok::<LawInputs, CallError>(LawInputs { owner, wars })
        })
    }, |value, ()| async move { Ok::<LawInputs, CallError>(value) }).await
}
/// How one owed offense ended. Unknown keeps the receipt and the scalar
/// unavailable; a later cold proof may resolve it, never replay the delta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CrimeDisposition { Committed, Aborted, Unknown }

/// One frozen accepted offense owned by the existing replay node.
#[derive(Clone)]
pub(crate) struct CrimeAttempt {
    event: crate::lua::events::GameEvent,
    key: String,
    source: crate::space::combat_facts::CombatSource,
    disposition: std::sync::Arc<std::sync::Mutex<Option<CrimeDisposition>>>,
    acceptance: std::sync::Arc<std::sync::Mutex<Option<tokio::sync::oneshot::Sender<bool>>>>,
}

impl CrimeAttempt {
    pub(crate) fn new(event: crate::lua::events::GameEvent, key: String, source: crate::space::combat_facts::CombatSource) -> Self {
        Self { event, key, source, disposition: std::sync::Arc::new(std::sync::Mutex::new(None)), acceptance: std::sync::Arc::new(std::sync::Mutex::new(None)) }
    }
    pub(crate) fn event(&self) -> &crate::lua::events::GameEvent { &self.event }
    pub(crate) fn key(&self) -> &str { &self.key }
    /// Unknown and an absent result stay owed. Only a proved commit or a
    /// fenced absence resolves this victim.
    pub(crate) fn resolved(&self) -> bool { self.disposition.lock().ok().is_some_and(|slot| matches!(*slot, Some(CrimeDisposition::Committed | CrimeDisposition::Aborted))) }
    pub(crate) fn finish(&self, disposition: CrimeDisposition) { if let Ok(mut slot) = self.disposition.lock() { if !matches!(*slot, Some(CrimeDisposition::Committed)) { *slot = Some(disposition); } } }
    #[cfg(all(test, feature = "tests-effects"))]
    pub(crate) fn disposition(&self) -> Option<CrimeDisposition> { self.disposition.lock().ok().and_then(|slot| *slot) }
    pub(crate) fn hold_acceptance(&self, sender: tokio::sync::oneshot::Sender<bool>) { if let Ok(mut slot) = self.acceptance.lock() { *slot = Some(sender); } }
    pub(crate) fn accept_owned(&self) { if let Ok(mut slot) = self.acceptance.lock() { if let Some(sender) = slot.take() { let _ = sender.send(true); } } }
    pub(crate) fn cancel_owned(&self) { if let Ok(mut slot) = self.acceptance.lock() { if let Some(sender) = slot.take() { let _ = sender.send(false); } } }
    pub(crate) fn source(&self) -> crate::space::combat_facts::CombatSource { self.source }
}

/// What the canonical claim decided before any security or right write.
pub(crate) enum Claim {
    New,
    ExistingExact,
}

fn crime_key(event: &crate::lua::events::GameEvent) -> Option<crate::db::outbox::SourceKey> {
    let crate::lua::events::GameEvent::CrimeAccepted { settlement, .. } = event else { return None };
    let identity = format!("{}:{}:{}:{}:{}",
        hex(settlement.source_instance), settlement.generation, settlement.sequence,
        settlement.target_id, hex(settlement.target_incarnation));
    Some(crate::db::outbox::SourceKey::canonical("CrimeAccepted", identity, 0))
}

fn hex(bytes: [u8; 16]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for byte in bytes { out.push(DIGITS[(byte >> 4) as usize] as char); out.push(DIGITS[(byte & 0x0f) as usize] as char); }
    out
}

fn journal_event(event: &crate::lua::events::GameEvent, key: &crate::db::outbox::SourceKey) -> Result<crate::dao::progress::JournalEvent, CallError> {
    let (occurred_at, context) = crate::lua::events::combat::metadata(event)
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("crime event has no metadata")))?;
    Ok(crate::dao::progress::JournalEvent {
        source_namespace: "business".into(), source_key: key.as_str().to_owned(),
        schema_version: crate::progress::codec::SCHEMA_VERSION, kind: event.kind().to_owned(),
        occurred_at, recorded_at: infinity_core::time::filetime_now(),
        payload: crate::progress::codec::encode(event).map_err(|error| CallError::Internal(error))?,
        context: serde_json::to_string(context).map_err(|error| CallError::Internal(error.into()))?,
        origin: context.origin.as_str().into(), ordinal: 0,
        subject_character_id: crate::lua::events::combat::subject(event),
    })
}

/// Claim one frozen offense inside the caller's transaction, then apply the
/// security delta and, for a character target, the kill right. An exact
pub(crate) async fn claim_in<X: Send>(
    tx: &crate::db::Transaction<'_>, outbox: &mut crate::db::outbox::Outbox<X>, registry: &crate::progress::Registry,
    writer: &SecurityWrite, latch: &std::sync::Arc<std::sync::Mutex<Option<CrimeCommit>>>, event: &crate::lua::events::GameEvent,
) -> Result<Claim, CallError> {
    let key = crime_key(event).ok_or_else(|| CallError::Internal(anyhow::anyhow!("not a crime event")))?;
    let journal = journal_event(event, &key)?;
    let aggressor = journal.subject_character_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("crime event has no subject")))?;
    if writer.character() != aggressor { return Err(unavailable()); }
    let (consumers, kinds) = registry.subscription_arrays();
    let claimed = crate::dao::progress::claim_crime(tx, &journal, consumers, kinds).await.map_err(infinity_service::call::db_err)?;
    let crate::lua::events::GameEvent::CrimeAccepted { penalty, right_expiry, target_owner, .. } = event else { unreachable!() };
    match claimed {
        crate::dao::progress::ClaimedCrime::ExistingExact { current_security } => {
            fill_commit(latch, current_security, Claim::ExistingExact)?;
            Ok(Claim::ExistingExact)
        }
        crate::dao::progress::ClaimedCrime::New { current_security } => {
            let value = if *penalty > 0.0 {
                super::shift_security(tx, outbox, writer, aggressor, *penalty, -10.0).await?
            } else { current_security };
            if let crate::lua::events::combat::AcceptedOwner::Character { character, expiry } = target_owner {
                let expiry = expiry.ok_or_else(|| CallError::Internal(anyhow::anyhow!("character crime has no right expiry")))?;
                if Some(expiry) != *right_expiry { return Err(CallError::Internal(anyhow::anyhow!("character right expiry mismatch"))); }
                crate::services::bounty::kill_rights::earn_in(tx, outbox, *character, aggressor, event_time(event), expiry).await?;
            }
            outbox.claimed_event(event.clone());
            fill_commit(latch, value, Claim::New)?;
            Ok(Claim::New)
        }
    }
}

fn event_time(event: &crate::lua::events::GameEvent) -> i64 {
    match event { crate::lua::events::GameEvent::CrimeAccepted { occurred_at, .. } => *occurred_at, _ => 0 }
}
async fn read_receipt(tx: &crate::db::Transaction<'_>, owner: i64, key: &str) -> Result<(Option<(f64, bool)>, Option<crate::progress::EventEnvelope>), CallError> {
    Ok((crate::dao::progress::locked_security(tx, owner).await.map_err(infinity_service::call::db_err)?, crate::dao::progress::source(tx, "business", key).await.map_err(infinity_service::call::db_err)?))
}
async fn prove_receipt(db: &Db, owner: i64, event: &crate::lua::events::GameEvent) -> CrimeDisposition {
    let Some(key) = crime_key(event) else { return CrimeDisposition::Unknown; };
    let proved = db.transaction(|tx, _: &mut ()| { let key = key.as_str().to_owned(); Box::pin(async move { read_receipt(tx, owner, &key).await }) }, |value, ()| async move { Ok::<_, CallError>(value) }).await;
    match proved {
        Ok((Some((value, false)), Some(stored))) if value.is_finite() && receipt_matches(event, &stored) => CrimeDisposition::Committed,
        Ok((Some(_), None)) => CrimeDisposition::Unknown,
        _ => CrimeDisposition::Unknown,
    }
}

/// One fenced proof of a frozen offense. The present receipt proves the whole
/// atomic result; a locked absence is an abort; a failed read stays unknown.
pub(crate) async fn prove_crime(db: &Db, owner: SecurityOwner, event: &crate::lua::events::GameEvent) -> CrimeDisposition {
    let key = match crime_key(event) { Some(key) => key, None => { owner.seal(); return CrimeDisposition::Unknown; } };
    let character = owner.writer().character();
    let proved = db.transaction(|tx, _: &mut ()| { let key = key.as_str().to_owned(); Box::pin(async move { read_receipt(tx, character, &key).await }) }, |value, ()| async move { Ok::<_, CallError>(value) }).await;
    match proved {
        Ok((Some((value, false)), Some(stored))) if value.is_finite() && receipt_matches(event, &stored) => {
            if owner.publish(value) { CrimeDisposition::Committed } else { CrimeDisposition::Unknown }
        }
        Ok((Some(_), None)) => { owner.seal(); CrimeDisposition::Aborted }
        _ => { owner.seal(); CrimeDisposition::Unknown }
    }
}

fn receipt_matches(event: &crate::lua::events::GameEvent, stored: &crate::progress::EventEnvelope) -> bool {
    let Ok(payload) = crate::progress::codec::encode(event) else { return false };
    let Some((_, context)) = crate::lua::events::combat::metadata(event) else { return false };
    let Ok(encoded) = serde_json::to_string(context) else { return false };
    stored.schema_version == crate::progress::codec::SCHEMA_VERSION && stored.kind == event.kind()
        && stored.payload == payload && stored.ordinal == 0 && stored.origin == context.origin.as_str()
        && stored.context == encoded && stored.subject_character_id == crate::lua::events::combat::subject(event)
        && stored.occurred_at == event_time(event)
}

/// Run one frozen accepted offense on the deferred owner. The character gate
/// is taken outside the transaction; AfterCommit publishes the returned
/// scalar before that gate drops. A may-execute error gets one proof.
pub(crate) async fn run_attempt(world: Option<std::sync::Arc<crate::space::World>>, system: i64, source: crate::space::combat_facts::CombatSource, event: crate::lua::events::GameEvent) {
    let Some(world) = world else { return; };
    let Some(aggressor) = crate::lua::events::combat::subject(&event) else { return; };
    let owner = match SecurityOwner::acquire(aggressor).await {
        Ok(owner) => owner,
        Err(_) => { finish_node(&world, system, &source, crime_key(&event).map(|key| key.as_str().to_owned()).unwrap_or_default(), CrimeDisposition::Unknown).await; return; }
    };
    let db = world.db().clone();
    let registry = db.progress_registry().clone();
    let writer = owner.writer();
    let committed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let committed_new = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let latch = std::sync::Arc::new(std::sync::Mutex::new(Some(CrimeCommit { owner: Some(owner), value: 0.0, kind: Claim::ExistingExact, committed: committed.clone(), committed_new: committed_new.clone(), published: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)) })));
    let dispatch_world = world.clone();
    let frozen = event.clone();
    let transaction_latch = latch.clone();
    let result = db.transaction(move |tx, outbox: &mut crate::db::outbox::Outbox| {
        let event = frozen.clone();
        let registry = registry.clone();
        let writer = writer.clone();
        let latch = transaction_latch.clone();
        outbox.crime_commit(latch.clone());
        Box::pin(async move { claim_in(tx, outbox, &registry, &writer, &latch, &event).await })
    }, |claim, outbox| async move { crate::db::outbox::dispatch_world(claim, outbox, &dispatch_world) }).await;
    let key = crime_key(&event).map(|key| key.as_str().to_owned()).unwrap_or_default();
    if let Err(error) = &result {
        tracing::warn!(target: "infinity_server::services::crimewatch::law", error = ?error, activation = ?source.activation, sequence = source.sequence, key, "crime attempt transaction failed");
    }
    let disposition = if committed.load(std::sync::atomic::Ordering::SeqCst) {
        if committed_new.load(std::sync::atomic::Ordering::SeqCst) {
            if let crate::lua::events::GameEvent::CrimeAccepted { aggressor, target_owner, .. } = &event {
                let victim = match target_owner { crate::lua::events::combat::AcceptedOwner::Character { character, .. } => *character, crate::lua::events::combat::AcceptedOwner::Corporation { .. } => *aggressor };
                super::apply_engagement(&db, &world, system, *aggressor, victim, true).await.ok();
            }
        }
        CrimeDisposition::Committed
    } else {
        let owner = { infinity_core::poison::lock_or_exit(latch.lock()).take().and_then(|mut commit| commit.owner.take()) };
        if let Some(owner) = owner { prove_crime(&db, owner, &event).await } else { CrimeDisposition::Unknown }
    };
    finish_node(&world, system, &source, key, disposition).await;
}

async fn finish_node(world: &std::sync::Arc<crate::space::World>, system: i64, source: &crate::space::combat_facts::CombatSource, key: String, disposition: CrimeDisposition) {
    let source = *source;
    world.post(system, move |s| { s.finish_crime_attempt(&source, &key, disposition); });
}

/// Ball corporation and alliance fields for one proved owner. `-1` is the
/// ball's existing empty alliance. This does not decide identity.
pub(crate) fn ball_affiliation(owner: &OwnerKind) -> (i64, i64) {
    match owner {
        OwnerKind::Character { corporation, alliance, .. } | OwnerKind::PlayerCorporation { corporation, alliance, .. } => (*corporation, alliance.unwrap_or(-1)),
        OwnerKind::Npc { corporation, .. } => (*corporation, -1),
        OwnerKind::Historical { .. } | OwnerKind::Unowned => (infinity_core::consts::OWNER_UNOWNED, -1),
    }
}

#[cfg(all(test, feature = "tests-combat"))] mod tests;
