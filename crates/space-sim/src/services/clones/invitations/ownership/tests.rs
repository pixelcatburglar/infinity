//! Owner, native-evidence and shutdown boundaries for accepted installations.
//!
//! The evidence cases drive the real owner value and the real native helper.
//! The shutdown case closes service acceptance, so it must run in its own
//! process; the batch runner skips it and runs it exactly by name.
use super::*;
use infinity_storage::dao::transaction_attempt::{self, AttemptStatus};
use crate::services::clones::invitations::{ClaimFacts, InstallationWitness, Resolution};
use std::future::Future;

async fn committed_xid(db: &crate::db::Db) -> String {
    db.transaction(|tx, _: &mut ()| {
        Box::pin(async move { Ok::<_, infinity_service::call::CallError>(transaction_attempt::current_in(tx).await.unwrap()) })
    }, |xid, ()| async move { Ok(xid) }).await.unwrap()
}

fn identity(guest: i64) -> crate::space::clone_bays::InvitationIdentity {
    crate::space::clone_bays::InvitationIdentity {
        id: 7, offerer: guest + 1, target: guest, ship: 11, module: 12, facility: 3,
        offerer_ship: 14, target_ship: 15, offerer_session: 16, target_session: 17,
    }
}

/// A committed history whose stored witness belongs to a different attempt is
/// not a closure: nothing is replayed, inferred or refunded.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn committed_history_without_its_own_witness_is_not_terminal() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    held.ready.await.expect("the real witness exists");
    let other = committed_xid(&db).await;
    {
        let mut data = lock(&held.owned.data);
        data.history = History::Committed;
        data.attempt.xid = Some(other);
    }
    assert_eq!(crate::services::clones::invitations::resolve_once(&held.owned, true).await, Resolution::EvidenceMissing);
    assert_ne!(lock(&held.owned.data).phase, Phase::Terminal, "a mismatched witness never closes the owner");
    held.release.take().unwrap().send(()).unwrap();
    let _ = held.runner.await;
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn committed_history_without_a_witness_is_not_terminal() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    held.ready.await.expect("the real claim exists");
    lock(&held.owned.data).attempt.witness = None;
    lock(&held.owned.data).history = History::Committed;
    assert_eq!(crate::services::clones::invitations::resolve_once(&held.owned, true).await, Resolution::EvidenceMissing);
    held.release.take().unwrap().send(()).unwrap();
    let _ = held.runner.await;
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn old_committed_accept_returns_without_consuming_a_new_offer() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    let mut successor = None;
    let mut runner_joined = false;
    let scenario = crate::tests::catch_scenario(async {
        (&mut held.ready).await.expect("the old claim is stored");
        held.release.take().unwrap().send(()).unwrap();
        let committed = (&mut held.runner).await;
        runner_joined = true;
        committed.unwrap().expect("the old installation commits");
        let identity = lock(&held.owned.data).claim.as_ref().unwrap().identity();
        let clone_id = lock(&held.owned.data).attempt.witness.as_ref().unwrap().clone_id;
        let destination = sde.map.systems().find(|row| row.solar_system_id != system && row.constellation_id.is_some() && row.region_id.is_some()).expect("second SDE system").solar_system_id;
        successor = Some(super::super::tests::offer_installation(&db, &world, &sde, destination).await);
        let next = successor.as_ref().unwrap();
        assert!(super::super::cancel(&world, next.guest.character).await);
        let next_host = next.offerer.character;
        let (guest_before, offerer_before, next_before) = (balance(&db, identity.target).await, balance(&db, identity.offerer).await, balance(&db, next_host).await);
        let guest_ship = held.offered.guest.ship;
        let guest_type = world.with(system, move |actor| actor.ball(guest_ship).unwrap().type_id).await.unwrap();
        let radius = f64::from(crate::services::ship::balls::radius(&sde, guest_type).unwrap());
        crate::services::ship::transport::relocate(&mut held.offered.client, crate::services::ship::transport::Destination::Space { system: destination, position: [-(radius + 150.0), 0.0, 0.0] }).await.expect("the original guest relocates");
        super::super::offer(&world, next_host, identity.target).await.expect("the same guest receives the successor offer");
        assert!(Arc::ptr_eq(&held.owned, infinity_core::poison::lock_or_exit(state().lock()).entries.get(&identity.target).expect("the old owner stays")));
        assert_ne!(lock(&held.owned.data).phase, Phase::Terminal, "the old owner is unresolved before accept");
        super::super::tests::call_clone(&mut held.offered, "AcceptShipCloneInstallation").await.expect("the old accept resolves the committed owner");
        assert!(world.with(destination, move |actor| actor.pinned_clone_quote(identity.target).is_some()).await.unwrap(), "the successor offer remains");
        assert_original_clone(&db, identity.target, clone_id).await;
        let rows = infinity_storage::dao::characters::clones::clones(&db, identity.target).await.unwrap();
        assert_eq!(rows[0].location_id, identity.ship);
        assert_eq!((balance(&db, identity.target).await, balance(&db, identity.offerer).await, balance(&db, next_host).await), (guest_before, offerer_before, next_before));
    }).await;
    if let Some(release) = held.release.take() { let _ = release.send(()); }
    if !runner_joined { let _ = (&mut held.runner).await; }
    if scenario.is_err() { let _ = super::super::resolve_once(&held.owned, true).await; }
    super::super::tests::cleanup_carried_offers(&db, held.offered.guest.character, held.offered.offerer.ship).await;
    if let Some(next) = successor {
        super::super::tests::cleanup_carried_offers(&db, held.offered.guest.character, next.offerer.ship).await;
        super::super::tests::cleanup_offered(&db, &world, next).await;
    }
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn sticky_dispatch_fault_stays_pending_after_prepared_is_consumed() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    held.ready.await.expect("the committed body exists");
    held.release.take().unwrap().send(()).unwrap();
    held.runner.await.unwrap().expect("the runner commits");
    {
        let mut data = lock(&held.owned.data);
        data.dispatch_unresolved = true;
        data.prepared = None;
        data.publication.target.done = true;
        data.publication.target.cache = true;
        data.publication.offerer.done = true;
        data.publication.offerer.cache = true;
    }
    assert_eq!(crate::services::clones::invitations::resolve_once(&held.owned, true).await, Resolution::Pending);
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}
/// A terminal owner re-reports its own history instead of reading the database
/// or starting a second settlement.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn terminal_owner_reports_its_history_without_a_second_read() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let owned = Arc::new(Owned {
        guest: 90_000_001,
        resources: Resources { world: World::new(db.clone(), sde.clone(), 1), db, sde },
        data: std::sync::Mutex::new(OwnedData {
            phase: Phase::Terminal, claim: None, original: None, attempt: Attempt::default(),
            history: History::Committed, prepared: None, publication: Publication::default(),
            running: None, resolving: false, step: None, step_seq: 0, step_lost: false, fault: None, dispatch_unresolved: false,
        }),
    });
    // A terminal owner re-reports its own history; the resolver is invoked from
    // a tracked run in production, and here directly on the same real value.
    assert_eq!(crate::services::clones::invitations::resolve_once(&owned, true).await, Resolution::Committed);
    lock(&owned.data).history = History::Aborted;
    assert_eq!(crate::services::clones::invitations::resolve_once(&owned, true).await, Resolution::Aborted);
}

/// A non-empty drain reports its unresolved owners and keeps them in memory.
/// The retained attempt is a real committed transaction whose stored witness
/// belongs to another attempt, so the final pass cannot close it. Run this
/// exact test in its own process (it closes service acceptance).
#[tokio::test]
#[ignore = "run this exact test in its own process; requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn nonempty_drain_reports_unresolved_owners_and_keeps_them() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let guest = 90_000_002;
    let retained = committed_xid(&db).await;
    let other = committed_xid(&db).await;
    let owned = Arc::new(Owned {
        guest,
        resources: Resources { world: World::new(db.clone(), sde.clone(), 1), db: db.clone(), sde },
        data: std::sync::Mutex::new(OwnedData {
            phase: Phase::Unresolved, claim: None, original: None,
            attempt: Attempt {
                ordinal: 1, xid: Some(retained.clone()),
                witness: Some(InstallationWitness {
                    claim: ClaimFacts { identity: identity(guest) },
                    clone_id: 1, fee: infinity_core::isk::IskAmount::from_cents(1).unwrap(), payee: guest + 1,
                    attempt: other,
                }),
                stage: AttemptStage::BodyReady,
            },
            history: History::Committed, prepared: None, publication: Publication::default(),
            running: None, resolving: false, step: None, step_seq: 0, step_lost: false, fault: None, dispatch_unresolved: false,
        }),
    });
    infinity_core::poison::lock_or_exit(state().lock()).entries.insert(guest, Arc::clone(&owned));
    let failure = drain().await.expect_err("committed history without its own witness is not a successful drain");
    assert!(failure.reasons.iter().any(|reason| *reason == "committed without result evidence"));
    assert_eq!(transaction_attempt::status_in(&db, &retained).await.unwrap(), AttemptStatus::Committed);
    let kept = infinity_core::poison::lock_or_exit(state().lock()).entries.contains_key(&guest);
    assert!(kept, "the owner is not dropped by the shutdown pass");
    infinity_core::poison::lock_or_exit(state().lock()).entries.remove(&guest);
}

/// A native attempt that is still in progress is a genuine Unknown. The final
/// pass reports it and keeps the owner; it does not install, refund or guess a
/// rollback. Run this exact test in its own process.
#[tokio::test]
#[ignore = "run this exact test in its own process; requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn in_progress_attempt_survives_the_final_pass() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let mut holder = crate::dao::tests::native_client().await;
    let tx = holder.transaction().await.unwrap();
    let xid = transaction_attempt::current_in(&tx).await.unwrap();
    assert_eq!(transaction_attempt::status_in(&db, &xid).await.unwrap(), AttemptStatus::Unknown);
    let guest = 90_000_003;
    let owned = Arc::new(Owned {
        guest,
        resources: Resources { world: World::new(db.clone(), sde.clone(), 1), db: db.clone(), sde },
        data: std::sync::Mutex::new(OwnedData {
            phase: Phase::Unresolved, claim: None, original: None,
            attempt: Attempt { ordinal: 1, xid: Some(xid.clone()), witness: None, stage: AttemptStage::Captured },
            history: History::Unknown, prepared: None, publication: Publication::default(),
            running: None, resolving: false, step: None, step_seq: 0, step_lost: false, fault: None, dispatch_unresolved: false,
        }),
    });
    infinity_core::poison::lock_or_exit(state().lock()).entries.insert(guest, Arc::clone(&owned));
    let failure = drain().await.expect_err("an in-progress native attempt is not a successful drain");
    assert!(failure.reasons.iter().any(|reason| *reason == "native attempt outcome unknown"));
    assert!(infinity_core::poison::lock_or_exit(state().lock()).entries.contains_key(&guest), "the unresolved owner stays");
    tx.rollback().await.unwrap();
    assert_eq!(transaction_attempt::status_in(&db, &xid).await.unwrap(), AttemptStatus::Aborted);
    infinity_core::poison::lock_or_exit(state().lock()).entries.remove(&guest);
}
/// A queued actor action that is dropped before it runs releases that step and
/// keeps the owner's claim. The next action can be reserved; the dropped one
/// is not run twice.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn dropped_actor_step_releases_only_that_step() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let owned = Arc::new(Owned {
        guest: 90_000_004,
        resources: Resources { world: World::new(db.clone(), sde.clone(), 1), db, sde },
        data: std::sync::Mutex::new(OwnedData {
            phase: Phase::Admitted, claim: None, original: None, attempt: Attempt::default(),
            history: History::NoBusinessWrite, prepared: None, publication: Publication::default(),
            running: None, resolving: false, step: None, step_seq: 0, step_lost: false, fault: None, dispatch_unresolved: false,
        }),
    });
    let step = begin_step(&owned).expect("the first action is reserved");
    let guard = StepGuard::arm(&owned, step);
    assert!(begin_step(&owned).is_none(), "an outstanding action blocks a second one");
    drop(guard);
    let data = lock(&owned.data);
    assert!(data.step.is_none() && data.step_lost, "the unexecuted action is recorded lost");
    drop(data);
    assert!(begin_step(&owned).is_some(), "the next legal action can be reserved");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run this exact test in its own process; requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn queued_settlement_drops_after_both_pilots_leave() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    let (guest, offerer, xid, clone_id) = committed_identity(&mut held).await;
    let (guest_after, offerer_after) = (balance(&db, guest).await, balance(&db, offerer).await);
    let chat = crate::chat::Hub::new(&infinity_config::Config::default().chat.domain, db.clone(), Arc::clone(&world));
    let offerer_identity = infinity_service::identity::Identity { char_id: offerer, ship_id: Some(held.offered.offerer.ship), corp_id: 0, station_id: None, system_id: Some(system) };
    held.offered.client.leave_world().await.expect("the guest leaves through its client");
    crate::services::presence::leave(&offerer_identity, None, &db, &world, &chat, &sde, Some(system), None, || ()).await.expect("the host leaves through presence");
    assert!(world.online_session(guest).is_none() && world.online_session(offerer).is_none());
    assert!(world.with(system, move |actor| actor.pilot_binding(guest).is_none() && actor.pilot_binding(offerer).is_none() && actor.pilots().next().is_none()).await.unwrap());
    let blocker = actor_blocker(&world, system).await;
    let mut resolver = Box::pin(super::super::resolve_once(&held.owned, true));
    wait_for_queued_step(&held.owned, resolver.as_mut()).await;
    {
        let data = lock(&held.owned.data);
        assert!(data.history == History::Committed && data.publication.target.complete() && data.publication.offerer.complete() && data.phase != Phase::Terminal && data.claim.is_some() && data.step.is_some());
    }
    drop(resolver);
    { let data = lock(&held.owned.data); assert!(data.step.is_some() && data.claim.is_some()); }
    let (fence_tx, fence_rx) = tokio::sync::oneshot::channel::<bool>();
    let fence = MailboxFence { signal: Some(fence_tx), executed: false };
    // ponytail: Tokio 1.54.1 drains this mailbox FIFO and drops each queued value before the next, so this fence proves the preceding resolver job was dropped. Replace it with an actor-exit witness if that mailbox changes.
    world.post(system, move |_actor| { let mut fence = fence; fence.executed = true; });
    blocker.fail();
    assert!(!fence_rx.await.expect("the following mailbox fence was dropped"), "the fence body did not run");
    let data = lock(&held.owned.data);
    assert!(data.step.is_none() && data.step_lost && data.history == History::Committed && data.phase != Phase::Terminal);
    assert!(data.claim.as_ref().is_some_and(|claim| claim.identity().target == guest) && data.attempt.xid.as_deref() == Some(xid.as_str()));
    assert_eq!(data.attempt.witness.as_ref().map(|witness| witness.clone_id), Some(clone_id));
    drop(data);
    close_acceptance();
    drain().await.expect("the shutdown drain settles the dropped owner");
    { let data = lock(&held.owned.data); assert!(data.phase == Phase::Terminal && data.running.is_none()); }
    assert!(!infinity_core::poison::lock_or_exit(state().lock()).entries.contains_key(&guest));
    assert_original_clone(&db, guest, clone_id).await;
    assert_eq!((balance(&db, guest).await, balance(&db, offerer).await), (guest_after, offerer_after));
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn late_settlement_records_the_terminal_result() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    let (guest, offerer, _, clone_id) = committed_identity(&mut held).await;
    let (guest_after, offerer_after) = (balance(&db, guest).await, balance(&db, offerer).await);
    let blocker = actor_blocker(&world, system).await;
    let mut resolver = Box::pin(super::super::resolve_once(&held.owned, true));
    wait_for_queued_step(&held.owned, resolver.as_mut()).await;
    {
        let data = lock(&held.owned.data);
        assert!(data.history == History::Committed && data.publication.target.complete() && data.publication.offerer.complete() && data.phase != Phase::Terminal && data.claim.is_some() && data.step.is_some());
    }
    drop(resolver);
    { let data = lock(&held.owned.data); assert!(data.step.is_some() && data.claim.is_some()); }
    blocker.release();
    world.with(system, |_actor| ()).await.expect("the marker follows the late settlement");
    {
        let data = lock(&held.owned.data);
        assert!(data.phase == Phase::Terminal && data.history == History::Committed && data.step.is_none() && !data.step_lost && data.claim.is_none());
    }
    for events in [notices(&mut held.offered.guest_notices), notices(&mut held.offered.notices)] {
        assert_eq!(events.iter().filter(|(name, _)| name == "OnAccountChange").count(), 1);
        assert_eq!(events.iter().filter(|(name, _)| name == "OnShipJumpCloneInstallationDone").count(), 1);
        assert_eq!(events.iter().filter(|(name, _)| name == "OnShipJumpCloneCacheInvalidated").count(), 1);
    }
    assert_original_clone(&db, guest, clone_id).await;
    assert_eq!((balance(&db, guest).await, balance(&db, offerer).await), (guest_after, offerer_after));
    super::super::tests::call_clone(&mut held.offered, "GetCloneState").await.expect("the later read reports the same owner");
    assert_original_clone(&db, guest, clone_id).await;
    assert_eq!((balance(&db, guest).await, balance(&db, offerer).await), (guest_after, offerer_after));
    assert!(notices(&mut held.offered.guest_notices).is_empty() && notices(&mut held.offered.notices).is_empty());
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}
async fn assert_original_clone(db: &crate::db::Db, guest: i64, clone_id: i64) {
    let rows = infinity_storage::dao::characters::clones::clones(db, guest).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].clone_id, clone_id);
}
async fn committed_identity(held: &mut Held) -> (i64, i64, String, i64) {
    (&mut held.ready).await.expect("the real claim and witness exist");
    held.release.take().unwrap().send(()).unwrap();
    (&mut held.runner).await.unwrap().expect("the real runner commits");
    let data = lock(&held.owned.data);
    (held.offered.guest.character, held.offered.offerer.character, data.attempt.xid.clone().unwrap(), data.attempt.witness.as_ref().unwrap().clone_id)
}
async fn actor_blocker(world: &Arc<World>, system: i64) -> ActorBlocker {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<bool>();
    world.post(system, move |_actor| { entered_tx.send(()).ok(); if release_rx.recv() == Ok(true) { panic!("the empty actor blocker was failed"); } });
    entered_rx.await.expect("the actor blocker is running");
    ActorBlocker { release: Some(release_tx) }
}
struct ActorBlocker { release: Option<std::sync::mpsc::Sender<bool>> }
impl ActorBlocker { fn release(mut self) { self.release.take().unwrap().send(false).expect("the blocker receives its release"); } fn fail(mut self) { self.release.take().unwrap().send(true).expect("the blocker receives its failure"); } }
async fn wait_for_queued_step<F: Future<Output = Resolution>>(owned: &Arc<Owned>, mut resolver: std::pin::Pin<&mut F>) {
    std::future::poll_fn(|context| match resolver.as_mut().poll(context) {
        std::task::Poll::Pending if lock(&owned.data).step.is_some() => std::task::Poll::Ready(()),
        std::task::Poll::Pending => std::task::Poll::Pending,
        std::task::Poll::Ready(_) => panic!("the resolver finished before its actor step was queued"),
    }).await;
}
struct MailboxFence { signal: Option<tokio::sync::oneshot::Sender<bool>>, executed: bool }
impl Drop for MailboxFence { fn drop(&mut self) { if let Some(sender) = self.signal.take() { sender.send(self.executed).ok(); } } }
struct Held {
    offered: super::super::tests::Offered,
    owned: Arc<Owned>,
    ready: tokio::sync::oneshot::Receiver<()>,
    release: Option<tokio::sync::oneshot::Sender<()>>,
    runner: tokio::task::JoinHandle<Result<(), infinity_service::call::CallError>>,
}

async fn hold_installation(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, system: i64, commit: bool) -> Held {
    let offered = super::super::tests::offer_installation(db, world, sde, system).await;
    let guest = offered.guest.character;
    let claim = world.with(system, move |actor| actor.claim_clone_installation(guest)).await.unwrap().expect("claimed");
    let identity = claim.identity();
    let quote = claim.quote().clone();
    let (offerer_session, target_session) = (world.online_session(identity.offerer).expect("offerer"), world.online_session(guest).expect("guest"));
    let (offerer_binding, target_binding) = world.with(system, move |actor| {
        let weak = |character: i64| actor.pilot_binding(character).map(Arc::downgrade);
        (weak(identity.offerer), weak(guest))
    }).await.unwrap();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();
    let release = std::sync::Arc::new(tokio::sync::Mutex::new(Some(release_rx)));
    let ready = std::sync::Arc::new(std::sync::Mutex::new(Some(ready_tx)));
    let owned = Arc::new(Owned::new(guest, Resources { world: Arc::clone(world), db: db.clone(), sde: Arc::clone(sde) }));
    {
        let mut data = lock(&owned.data);
        data.phase = Phase::Admitted;
        data.claim = Some(claim);
        data.original = Some(Original {
            offerer: identity.offerer, target: guest, ship: identity.ship, offerer_session, target_session,
            offerer_sender: offered.offerer_sender.clone(), target_sender: offered.client.notify_tx.clone(),
            offerer_binding: offerer_binding.unwrap_or_default(), target_binding: target_binding.unwrap_or_default(),
        });
    }
    let (owned_for_run, owned_for_callback, sde_for_run, db_for_run) = (Arc::clone(&owned), Arc::clone(&owned), Arc::clone(sde), db.clone());
    let runner = tokio::spawn(async move {
        db_for_run.transaction(move |tx, outbox: &mut crate::db::outbox::Outbox<crate::services::clones::CloneEffect>| {
            let (owned, sde, quote, release, ready) = (Arc::clone(&owned_for_run), Arc::clone(&sde_for_run), quote.clone(), std::sync::Arc::clone(&release), std::sync::Arc::clone(&ready));
            Box::pin(async move {
                let xid = transaction_attempt::current_in(tx).await.map_err(infinity_service::call::db_err)?;
                let facts = lock(&owned.data).claim.as_ref().map(ClaimFacts::from_claim).expect("the owner keeps the claim");
                { let mut data = lock(&owned.data); data.attempt = Attempt { ordinal: data.attempt.ordinal + 1, xid: Some(xid.clone()), stage: AttemptStage::Captured, witness: None }; data.history = History::Unknown; data.phase = Phase::Attempt; }
                let witness = super::super::install_from_facts(tx, outbox, &sde, facts, &quote, 1, xid).await?;
                { let mut data = lock(&owned.data); data.attempt.witness = Some(witness.clone()); data.attempt.stage = AttemptStage::BodyReady; }
                let ready = ready.lock().unwrap().take();
                if let Some(ready) = ready { let _ = ready.send(()); }
                if let Some(release) = release.lock().await.take() { let _ = release.await; }
                if commit { Ok(witness) } else { Err(infinity_service::call::notify_error(infinity_core::messages::JUMP_CLONE_NOT_FOUND)) }
            })
        }, move |_witness, outbox| { let owned = Arc::clone(&owned_for_callback); async move { lock(&owned.data).prepared = Some(outbox); Ok(()) } }).await
    });

    infinity_core::poison::lock_or_exit(state().lock()).entries.insert(guest, Arc::clone(&owned));
    Held { offered, owned, ready: ready_rx, release: Some(release_tx), runner }
}

async fn service() -> (crate::db::Db, Arc<infinity_sde::Sde>, Arc<World>, i64) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = sde.map.systems().next().map(|system| system.solar_system_id).expect("SDE solar system");
    (db.clone(), sde.clone(), World::new(db, sde, 1), system)
}

async fn balance(db: &crate::db::Db, character: i64) -> f64 {
    db.query_one("SELECT balance::float8 AS balance FROM game.characters WHERE character_id=$1", &[&character]).await.unwrap().get("balance")
}
fn notices(receiver: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)>) -> Vec<(String, Vec<marshal::Value>)> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() { events.push(event); }
    events
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn open_runner_transaction_stays_unknown_until_it_commits() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    held.ready.await.expect("the body stored its witness before the barrier");
    let guest = held.offered.guest.character;
    let offerer = held.offered.offerer.character;
    let (guest_before, offerer_before) = (balance(&db, guest).await, balance(&db, offerer).await);
    let fee = lock(&held.owned.data).claim.as_ref().unwrap().quote().fee().wire_isk();
    super::super::tests::call_clone(&mut held.offered, "GetCloneState").await.expect("legal read while open");
    let data = lock(&held.owned.data);
    assert_eq!(data.history, History::Unknown);
    assert!(data.claim.is_some() && data.original.is_some() && data.attempt.xid.is_some() && data.attempt.witness.is_some());
    let xid = data.attempt.xid.clone().unwrap();
    drop(data);
    held.release.take().unwrap().send(()).unwrap();
    held.runner.await.unwrap().expect("the runner commits");
    db.execute("UPDATE game.characters SET balance=balance+1 WHERE character_id=$1", &[&guest]).await.unwrap();
    super::super::tests::call_clone(&mut held.offered, "GetCloneState").await.expect("the committed attempt is classified");
    assert_eq!(transaction_attempt::status_in(&db, &xid).await.unwrap(), AttemptStatus::Committed);
    assert_eq!(infinity_storage::dao::characters::clones::clones(&db, guest).await.unwrap().len(), 1);
    assert_eq!(balance(&db, guest).await, guest_before - fee + 1.0);
    assert_eq!(balance(&db, offerer).await, offerer_before + fee);
    super::super::tests::call_clone(&mut held.offered, "GetCloneState").await.expect("a second read does not install again");
    assert_eq!(infinity_storage::dao::characters::clones::clones(&db, guest).await.unwrap().len(), 1);
    assert_eq!(balance(&db, guest).await, guest_before - fee + 1.0);
    let guest_events = notices(&mut held.offered.guest_notices);
    let offerer_events = notices(&mut held.offered.notices);
    for (events, character, amount) in [(guest_events, guest, guest_before - fee + 1.0), (offerer_events, offerer, offerer_before + fee)] {
        assert_eq!(events.iter().filter(|(name, _)| name == "OnAccountChange").count(), 1);
        assert_eq!(events.iter().filter(|(name, _)| name == "OnShipJumpCloneInstallationDone").count(), 1);
        assert_eq!(events.iter().filter(|(name, _)| name == "OnShipJumpCloneCacheInvalidated").count(), 1);
        let account = events.iter().find(|(name, _)| name == "OnAccountChange").unwrap();
        assert_eq!(account.1.first().and_then(marshal::Value::as_text).as_deref(), Some("cash"));
        assert_eq!(account.1.get(1).and_then(marshal::Value::as_int), Some(character));
        assert_eq!(account.1.get(2).and_then(marshal::Value::as_float), Some(amount));
    }
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn aborted_runner_transaction_is_resolved_by_the_same_accept() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, false).await;
    held.ready.await.expect("the aborted body stored its witness");
    let guest = held.offered.guest.character;
    let offerer = held.offered.offerer.character;
    let (guest_before, offerer_before) = (balance(&db, guest).await, balance(&db, offerer).await);
    super::super::tests::call_clone(&mut held.offered, "GetCloneState").await.expect("unknown while open");
    let (xid, retained) = { let data = lock(&held.owned.data); (data.attempt.xid.clone().unwrap(), data.claim.is_some() && data.original.is_some()) };
    assert!(retained, "the aborted owner keeps its claim and both original participants");
    held.release.take().unwrap().send(()).unwrap();
    assert!(held.runner.await.unwrap().is_err(), "the runner aborts");
    assert_eq!(transaction_attempt::status_in(&db, &xid).await.unwrap(), AttemptStatus::Aborted);
    assert!(infinity_storage::dao::characters::clones::clones(&db, guest).await.unwrap().is_empty());
    assert_eq!((balance(&db, guest).await, balance(&db, offerer).await), (guest_before, offerer_before));
    super::super::tests::call_clone(&mut held.offered, "AcceptShipCloneInstallation").await.expect("the same accept resolves and installs once");
    assert_eq!(infinity_storage::dao::characters::clones::clones(&db, guest).await.unwrap().len(), 1);
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}
#[tokio::test]
#[ignore = "run this exact test in its own process; requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn later_guest_finishes_before_the_first_and_a_cancelled_waiter_does_not_strand_it() {
    let (db, sde, world, system) = service().await;
    let mut first = hold_installation(&db, &world, &sde, system, true).await;
    let mut second = hold_installation(&db, &world, &sde, system, true).await;
    first.ready.await.expect("the first body is ready");
    second.ready.await.expect("the second body is ready");
    let (release_a, gate_a) = tokio::sync::oneshot::channel::<()>();
    let (release_b, gate_b) = tokio::sync::oneshot::channel::<()>();
    let track = |owned: Arc<Owned>, gate: tokio::sync::oneshot::Receiver<()>| {
        let mut state = infinity_core::poison::lock_or_exit(state().lock());
        let (reply, answer) = tokio::sync::oneshot::channel();
        let task_owned = Arc::clone(&owned);
        let handle = state.tasks.spawn(async move { gate.await.ok(); let outcome = super::super::resume_body(&task_owned).await; let _ = reply.send(outcome); });
        let id = handle.id();
        let done = register(&mut state, &owned, id);
        (id, answer, done)
    };
    let (id_a, answer_a, done_a) = track(Arc::clone(&first.owned), gate_a);
    let (id_b, answer_b, done_b) = track(Arc::clone(&second.owned), gate_b);
    let mut first_wait = Box::pin(joined(id_a, answer_a, done_a));
    let mut second_wait = Box::pin(joined(id_b, answer_b, done_b));
    let first_polled = std::future::poll_fn(|context| std::task::Poll::Ready(first_wait.as_mut().poll(context))).await;
    assert!(first_polled.is_pending(), "the first waiter holds the reaper");
    let second_polled = std::future::poll_fn(|context| std::task::Poll::Ready(second_wait.as_mut().poll(context))).await;
    assert!(second_polled.is_pending(), "the second waiter is queued behind the first");
    close_acceptance();
    let mut third = Box::pin(drain());
    let polled = std::future::poll_fn(|context| std::task::Poll::Ready(third.as_mut().poll(context))).await;
    assert!(polled.is_pending(), "the drain is queued behind the first reaper");
    drop(third);
    assert!(infinity_core::poison::lock_or_exit(state().lock()).closed);
    release_b.send(()).unwrap();
    let first_wait = tokio::spawn(first_wait);
    assert!(second_wait.await.is_ok(), "the second guest finishes while the first remains blocked");
    assert!(!infinity_core::poison::lock_or_exit(state().lock()).task_owners.contains_key(&id_b), "the second task is attributed");
    assert_eq!(lock(&first.owned.data).running, Some(id_a), "the first task is still owned");
    release_a.send(()).unwrap();
    assert!(first_wait.await.unwrap().is_ok(), "the first guest finishes from its own task");
    first.release.take().unwrap().send(()).unwrap();
    second.release.take().unwrap().send(()).unwrap();
    let _ = first.runner.await;
    let _ = second.runner.await;
    for offered in [first.offered, second.offered] {
        super::super::tests::cleanup_offered(&db, &world, offered).await;
    }
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn cancelled_accept_waiter_keeps_the_completed_installation() {

    let (db, sde, world, system) = service().await;
    let mut offered = super::super::tests::offer_installation(&db, &world, &sde, system).await;
    let guest = offered.guest.character;
    let offerer = offered.offerer.character;
    let (guest_before, offerer_before) = (balance(&db, guest).await, balance(&db, offerer).await);
    let fee = world.with(system, move |actor| actor.pinned_clone_quote(guest).map(|quote| quote.fee().wire_isk())).await.unwrap().unwrap();
    let owned = Arc::new(Owned::new(guest, Resources { world: Arc::clone(&world), db: db.clone(), sde: Arc::clone(&sde) }));
    infinity_core::poison::lock_or_exit(state().lock()).entries.insert(guest, Arc::clone(&owned));
    let request = AcceptRequest { expected: world.online_session(guest).expect("guest session"), sender: offered.client.notify_tx.clone() };
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let (reply, answer) = tokio::sync::oneshot::channel();
    let body_owned = Arc::clone(&owned);
    let (id, done) = {
        let mut service_state = infinity_core::poison::lock_or_exit(state().lock());
        let handle = service_state.tasks.spawn(async move {
            let mut body = Box::pin(super::super::accept_body(&body_owned, request, infinity_core::time::filetime_now()));
            std::future::poll_fn(|context| match body.as_mut().poll(context) {
                std::task::Poll::Pending if lock(&body_owned.data).claim.is_some() => std::task::Poll::Ready(()),
                std::task::Poll::Pending => std::task::Poll::Pending,
                std::task::Poll::Ready(_) => panic!("the body finished before its admitted claim was paused"),
            }).await;
            ready_tx.send(()).ok();
            release_rx.await.expect("the admitted body is released");
            reply.send(body.await).ok();
        });
        let id = handle.id();
        (id, register(&mut service_state, &owned, id))
    };
    let mut waiter = Box::pin(joined(id, answer, done));
    assert!(std::future::poll_fn(|context| std::task::Poll::Ready(waiter.as_mut().poll(context))).await.is_pending());
    ready_rx.await.expect("the body paused after storing its claim");
    assert!(std::sync::Arc::ptr_eq(&owned, infinity_core::poison::lock_or_exit(state().lock()).task_owners.get(&id).expect("the same owner owns the task")));
    assert!(lock(&owned.data).claim.is_some());
    drop(waiter);
    release_tx.send(()).unwrap();
    join_all().await;
    assert!(!infinity_core::poison::lock_or_exit(state().lock()).task_owners.contains_key(&id));
    {
        let data = lock(&owned.data);
        assert!(data.running.is_none() && data.history == History::Committed && data.phase == Phase::Terminal);
    }
    assert_eq!(infinity_storage::dao::characters::clones::clones(&db, guest).await.unwrap().len(), 1);
    super::super::tests::call_clone(&mut offered, "GetCloneState").await.expect("the later read does not install again");
    assert_eq!(infinity_storage::dao::characters::clones::clones(&db, guest).await.unwrap().len(), 1);
    assert_eq!(balance(&db, guest).await, guest_before - fee);
    assert_eq!(balance(&db, offerer).await, offerer_before + fee);
    for events in [notices(&mut offered.guest_notices), notices(&mut offered.notices)] {
        assert_eq!(events.iter().filter(|(name, _)| name == "OnAccountChange").count(), 1);
        assert_eq!(events.iter().filter(|(name, _)| name == "OnShipJumpCloneInstallationDone").count(), 1);
        assert_eq!(events.iter().filter(|(name, _)| name == "OnShipJumpCloneCacheInvalidated").count(), 1);
    }
    super::super::tests::cleanup_offered(&db, &world, offered).await;
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn low_balance_refusal_keeps_both_wallets_and_installs_nothing() {
    let (db, sde, world, system) = service().await;
    let mut offered = super::super::tests::offer_installation(&db, &world, &sde, system).await;
    let changed = db.execute("UPDATE game.characters SET balance=0 WHERE character_id=$1", &[&offered.guest.character]).await.unwrap();
    assert_eq!(changed, 1, "the guest balance change applies");
    let (guest_before, offerer_before) = (balance(&db, offered.guest.character).await, balance(&db, offered.offerer.character).await);
    let fee = world.with(system, move |actor| actor.pinned_clone_quote(offered.guest.character).map(|quote| quote.fee())).await.unwrap().unwrap();
    let refused = super::super::tests::call_clone(&mut offered, "AcceptShipCloneInstallation").await;
    assert_user_error(refused, infinity_economy::wallets::not_enough_money(infinity_core::isk::IskAmount::ZERO, fee));
    assert!(infinity_storage::dao::characters::clones::clones(&db, offered.guest.character).await.unwrap().is_empty());
    assert_eq!((balance(&db, offered.guest.character).await, balance(&db, offered.offerer.character).await), (guest_before, offerer_before));
    super::super::tests::cleanup_offered(&db, &world, offered).await;
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn capacity_refusal_keeps_both_wallets_and_installs_nothing() {
    let (db, sde, world, system) = service().await;
    let mut offered = super::super::tests::offer_installation(&db, &world, &sde, system).await;
    let changed = db.execute("UPDATE game.item_attributes SET value=0 WHERE item_id=$1 AND attribute_id=$2", &[&offered.offerer.ship, &infinity_core::consts::dogma::ATTR_MAX_JUMP_CLONES]).await.unwrap();
    assert_eq!(changed, 1, "the host capacity change applies");
    let (guest_before, offerer_before) = (balance(&db, offered.guest.character).await, balance(&db, offered.offerer.character).await);
    let capacity = world.with(system, move |actor| actor.pinned_clone_quote(offered.guest.character).and_then(|quote| quote.policy().clone_bays().and_then(|policy| policy.message(crate::lua::content::clone_bays::CAPACITY).map(str::to_owned)))).await.unwrap().expect("pinned capacity text");
    let refused = super::super::tests::call_clone(&mut offered, "AcceptShipCloneInstallation").await;
    assert_user_error(refused, infinity_service::call::notify_error(&capacity));
    assert!(infinity_storage::dao::characters::clones::clones(&db, offered.guest.character).await.unwrap().is_empty());
    assert_eq!((balance(&db, offered.guest.character).await, balance(&db, offered.offerer.character).await), (guest_before, offerer_before));
    super::super::tests::cleanup_offered(&db, &world, offered).await;
}
fn assert_user_error(actual: infinity_service::call::CallResult, expected: infinity_service::call::CallError) {
    match (actual, expected) {
        (Err(infinity_service::call::CallError::User { msg, dict }), infinity_service::call::CallError::User { msg: expected_msg, dict: expected_dict }) => {
            assert_eq!(msg, expected_msg);
            assert_eq!(dict, expected_dict);
        }
        (actual, expected) => panic!("expected a structured user error, got {actual:?} / {expected:?}"),
    }
}
#[tokio::test]
#[ignore = "run this exact test in its own process; requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn zero_fee_installs_once_and_a_second_read_does_not_repeat_it() {
    let (db, sde, world, system) = service().await;
    super::super::tests::publish_vat_policy(&db, &world, Some(0)).await;
    let mut offered = super::super::tests::offer_installation(&db, &world, &sde, system).await;
    let guest = offered.guest.character;
    let offerer = offered.offerer.character;
    assert_eq!(world.with(system, move |actor| actor.pinned_clone_quote(guest).map(|quote| quote.fee())).await.unwrap(), Some(infinity_core::isk::IskAmount::ZERO));
    let changed = db.execute("UPDATE game.characters SET balance=0 WHERE character_id=$1", &[&guest]).await.unwrap();
    assert_eq!(changed, 1);
    let (guest_before, offerer_before) = (balance(&db, guest).await, balance(&db, offerer).await);
    super::super::tests::call_clone(&mut offered, "AcceptShipCloneInstallation").await.expect("a zero fee installs");
    let clone_id = { let rows = infinity_storage::dao::characters::clones::clones(&db, guest).await.unwrap(); assert_eq!(rows.len(), 1); rows[0].clone_id };
    assert!(db.query("SELECT item_id FROM game.items WHERE jump_clone_id=$1", &[&clone_id]).await.unwrap().is_empty());
    assert_eq!((balance(&db, guest).await, balance(&db, offerer).await), (guest_before, offerer_before));
    for events in [notices(&mut offered.guest_notices), notices(&mut offered.notices)] {
        assert_eq!(events.iter().filter(|(name, _)| name == "OnAccountChange").count(), 0);
        assert_eq!(events.iter().filter(|(name, _)| name == "OnShipJumpCloneInstallationDone").count(), 1);
        assert_eq!(events.iter().filter(|(name, _)| name == "OnShipJumpCloneCacheInvalidated").count(), 1);
    }
    super::super::tests::call_clone(&mut offered, "GetCloneState").await.expect("the second read does not install again");
    assert_original_clone(&db, guest, clone_id).await;
    assert_eq!((balance(&db, guest).await, balance(&db, offerer).await), (guest_before, offerer_before));
    assert!(notices(&mut offered.guest_notices).is_empty() && notices(&mut offered.notices).is_empty());
    super::super::tests::cleanup_offered(&db, &world, offered).await;
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn cancelled_get_clone_state_waiter_keeps_the_completed_installation() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    held.ready.await.expect("the body is stored before the read waiter is cancelled");
    let guest = held.offered.guest.character;
    let owned = Arc::clone(&held.owned);
    let mut offered = held.offered;
    let mut acceptance = Box::pin(super::super::tests::call_clone(&mut offered, "GetCloneState"));
    let polled = std::future::poll_fn(|context| std::task::Poll::Ready(acceptance.as_mut().poll(context))).await;
    assert!(polled.is_pending(), "the legal read waits while the body is held");
    let id = lock(&owned.data).running.expect("the read registered its service task");
    assert!(std::sync::Arc::ptr_eq(&owned, infinity_core::poison::lock_or_exit(state().lock()).task_owners.get(&id).expect("the same owner owns the task")));
    drop(acceptance);
    held.offered = offered;
    join_all().await;
    assert!(!infinity_core::poison::lock_or_exit(state().lock()).task_owners.contains_key(&id), "the cancelled read is attributed while the body stays open");
    assert_eq!(lock(&owned.data).history, History::Unknown);
    held.release.take().unwrap().send(()).unwrap();
    held.runner.await.unwrap().expect("cancelling the read does not abort the runner");
    super::super::tests::call_clone(&mut held.offered, "GetCloneState").await.expect("the later legal read classifies the same owner");
    let data = lock(&owned.data);
    assert_eq!(data.phase, Phase::Terminal);
    assert_eq!(data.history, History::Committed);
    drop(data);
    assert_eq!(infinity_storage::dao::characters::clones::clones(&db, guest).await.unwrap().len(), 1);
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn panicked_tracked_task_keeps_its_evidence() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    held.ready.await.expect("the evidence exists before the tracked task panics");
    let xid = lock(&held.owned.data).attempt.xid.clone().unwrap();
    let witness = lock(&held.owned.data).attempt.witness.clone().unwrap();
    let (reply, answer) = tokio::sync::oneshot::channel();
    let id = {
        let mut state = infinity_core::poison::lock_or_exit(state().lock());
        let handle = state.tasks.spawn(async { panic!("tracked installation failed"); });
        let id = handle.id();
        let done = register(&mut state, &held.owned, id);
        (id, done)
    };
    let (id, done) = id;
    drop(reply);
    assert!(joined(id, answer, done).await.is_err(), "the panicked task has no outcome");
    let data = lock(&held.owned.data);
    assert!(data.running.is_none() && data.fault.is_some() && data.claim.is_some());
    assert_eq!(data.attempt.xid.as_deref(), Some(xid.as_str()));
    assert_eq!(data.attempt.witness.as_ref().map(|item| item.clone_id), Some(witness.clone_id));
    drop(data);
    held.release.take().unwrap().send(()).unwrap();
    let _ = held.runner.await;
    super::super::tests::call_clone(&mut held.offered, "GetCloneState").await.expect("the legal resume uses the retained evidence");
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}

#[tokio::test]
#[ignore = "run this exact test in its own process; requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn cancelled_drain_keeps_the_same_owner() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    held.ready.await.expect("the unresolved body is stored");
    let guest = held.offered.guest.character;
    let owned = Arc::clone(&held.owned);
    close_acceptance();
    let mut draining = Box::pin(drain());
    let polled = std::future::poll_fn(|context| std::task::Poll::Ready(draining.as_mut().poll(context))).await;
    assert!(polled.is_pending(), "the drain waits for the unresolved installation");
    let id = lock(&owned.data).running.expect("the drain registered its service task");
    assert!(infinity_core::poison::lock_or_exit(state().lock()).task_owners.contains_key(&id));
    drop(draining);
    join_all().await;
    assert!(!infinity_core::poison::lock_or_exit(state().lock()).task_owners.contains_key(&id), "the cancelled drain is attributed while the body stays open");
    assert!(std::sync::Arc::ptr_eq(&owned, infinity_core::poison::lock_or_exit(state().lock()).entries.get(&guest).expect("the same owner stays")));
    assert!(lock(&owned.data).claim.is_some() && lock(&owned.data).attempt.xid.is_some());
    held.release.take().unwrap().send(()).unwrap();
    held.runner.await.unwrap().expect("the cancelled drain does not abort the installation");
    assert!(lock(&owned.data).claim.is_some() && lock(&owned.data).attempt.xid.is_some());
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn replacement_binding_succeeds_while_the_old_owner_is_pending() {
    let (db, sde, world, system) = service().await;
    let mut held = hold_installation(&db, &world, &sde, system, true).await;
    held.ready.await.expect("the old installation is unresolved");
    let guest = held.offered.guest.character;
    let old = lock(&held.owned.data).original.as_ref().unwrap().target_sender.clone();
    let ship = held.offered.guest.ship;
    let xid = lock(&held.owned.data).attempt.xid.clone().unwrap();
    let cfg = std::sync::Arc::new(infinity_config::Config::default());
    let login = crate::handshake::Login { user_id: guest, user_name: format!("replacement-{guest}"), role: 0, client_id: guest + 1, session_id: guest + 1, language_id: "EN".into() };
    let (_listener, _peer, mut replacement_client) = crate::services::tests::connected_client(db.clone(), sde.clone(), std::sync::Arc::clone(&world), cfg, login).await;
    replacement_client.session.apply(vec![("charid", marshal::Value::Int(guest)), ("shipid", marshal::Value::Int(ship)), ("solarsystemid", marshal::Value::Int(system)), ("solarsystemid2", marshal::Value::Int(system))]);
    let (replacement, replacement_notices) = tokio::sync::mpsc::unbounded_channel();
    replacement_client.notify_tx = replacement.clone();
    let mut replacement_notices = replacement_notices;
    held.release.take().unwrap().send(()).unwrap();
    held.runner.await.unwrap().expect("the runner commits before the old client leaves");
    let data = lock(&held.owned.data);
    assert_eq!(data.history, History::Unknown);
    assert!(data.claim.is_some() && data.attempt.xid.as_deref() == Some(xid.as_str()) && data.attempt.witness.is_some());
    drop(data);
    let mut old_client = std::mem::replace(&mut held.offered.client, replacement_client);
    old_client.leave_world().await.expect("the original client leaves through its lifecycle");
    drop(old_client);
    let bound = world.bind_pilot(guest, held.offered.client.notify_tx.clone(), None, None).expect("the replacement binds while the old owner is pending");
    held.offered.client.binding = Some(std::sync::Arc::clone(&bound));
    world.register_pilot(guest, held.offered.client.notify_tx.clone());
    world.set_online_session(guest, Some(infinity_core::session::OnlineSession { corp_account_key: None,
        character_id: guest, user_id: Some(guest), session_id: held.offered.client.session.sid, ship_id: Some(ship), station_id: None,
        system_id: Some(system), corporation_id: None, alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0,
    }));
    assert!(!bound.sender().same_channel(&old));
    super::super::tests::call_clone(&mut held.offered, "GetCloneState").await.expect("the replacement can read the committed result");
    assert!(replacement_notices.try_recv().is_err(), "the replacement receives none of the old notices");
    super::super::tests::cleanup_offered(&db, &world, held.offered).await;
}

#[tokio::test]
#[ignore = "run this exact test in its own process; requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn closing_stops_acceptance_and_an_empty_drain_costs_no_proof() {
    crate::tests::init_config();
    assert_eq!(unfinished().owners, 0);
    close_acceptance();
    assert!(infinity_core::poison::lock_or_exit(state().lock()).closed, "acceptance reports the closed state");
    assert_eq!(unfinished().owners, 0);
    drain().await.expect("an empty closed service drains");
    assert_eq!(unfinished().owners, 0);
}
