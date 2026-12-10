//! Own-cargo Drop to Scoop proofs. They call the real ship RPC adapter and the
//! same scheduler finalizer; a direct service call is not treated as native success.
use infinity_core::consts::{GROUP_SOLAR_SYSTEM, FLAG_CARGO};
use marshal::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::{atomic::AtomicBool, Arc};
use tokio::time::{Duration, Instant};

use infinity_storage::dao::items::{inventory, loading::{load_items, ItemQuery}, parent_locks::{LockRequest, LockStrength}, space_items};
use crate::db::transaction::fixtures::commit_result::{CommitResultControl, CommitResultGate};
use crate::services::{drones::tests::fixture::Fixture, ship::{self, deployables::{jobs, terminal::{Attempt, PendingTerminal}}}}; use infinity_service::call::{Call, CallError};
use crate::space::combat::PendingCombat;
use crate::services::tests::fixture::native_drop_item;
#[path = "tests/runtime.rs"]
mod runtime;
#[path = "tests/refusal.rs"]
mod refusal;
#[path = "tests/lifecycle.rs"]
mod lifecycle;
#[path = "tests/depot.rs"]
mod depot;
#[path = "tests/tractor.rs"]
mod tractor;
#[path = "tests/tractor_support.rs"]
mod tractor_support;
#[path = "tests/cyno.rs"]
mod cyno;
#[path = "tests/micro_jump.rs"]
mod micro_jump;
#[path = "tests/observatory.rs"]
mod observatory;
#[cfg(all(feature = "tests-content", feature = "tests-combat"))]
#[path = "tests/scanning.rs"]
mod scanning;
use runtime::{cleanup_cold, cold_runtime, owned_case, MobileSender};

const BOUND: Duration = Duration::from_secs(30);
/// The process-scoped content host outlives each sequential deployment owner.
async fn start_content_host() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).expect("deployables content configuration");
    let chat = crate::chat::Hub::new(&config.chat.domain, db.clone(), world.clone());
    crate::lua::initialize_content(&config.lua, &db, &sde).await.unwrap();
    crate::lua::start(&config, &db, &sde, &world, &chat).await.unwrap();
}


async fn open(keys: Option<std::sync::mpsc::Sender<(i64, i64, i64)>>) -> (Fixture, i32) {
    let mut fixture = match keys { Some(keys) => Fixture::real_system_with_keys(keys).await, None => Fixture::real_system().await };
    fixture.relocate_legal().await;
    let disruptor = fixture.sde.types.iter().find(|ty| fixture.sde.space_components.decay(ty.type_id).is_some()).expect("published mobile disruptor").type_id;
    let (owner, ship) = (fixture.owner, fixture.ship);
    fixture.db.execute("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,$4,1,true)", &[&disruptor, &owner, &ship, &FLAG_CARGO]).await.unwrap();
    fixture.client.session.apply(vec![("solarsystemid", Value::Int(fixture.system)), ("shipid", Value::Int(ship)), ("charid", Value::Int(owner))]);
    (fixture, disruptor)
}

async fn source_id(db: &crate::db::Db, owner: i64, type_id: i32) -> i64 {
    db.query_one("SELECT item_id FROM game.items WHERE owner_id=$1 AND type_id=$2 AND flag_id=$3", &[&owner, &type_id, &FLAG_CARGO]).await.unwrap().get("item_id")
}

async fn native_drop(fixture: &mut Fixture, type_id: i32, keys: Option<&MobileSender>) -> i64 {
    let id = source_id(&fixture.db, fixture.owner, type_id).await;
    if let Some(keys) = keys { keys.send((id, None)).unwrap(); }
    native_drop_item(&mut fixture.client, fixture.system, id).await
}


fn native_scoop(client: &mut crate::client::Client, system: i64, item: i64) -> impl Future<Output = Result<(), CallError>> + Send + '_ {
    let kwargs = Value::None;
    let params = Value::tuple([Value::Int(system), Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
    let args = [Value::Int(item)];
    async move {
        let call = Call { request: None, service: "ship", method: "Scoop", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
        ship::dispatch(client, &call).await.unwrap().map(|_| ())
    }
}

struct Claim { saved: i64, epoch: i64, combat: u64, field: Arc<AtomicBool>, capture: crate::space::system::TerminalCapture }

async fn claim(world: &crate::space::World, system: i64, item: i64, deployment: i64, operation: i64) -> Option<Claim> {
    world.with(system, move |actor| actor.terminal_claim(item, deployment, operation)).await.unwrap()
        .map(|(saved, epoch, combat, field, capture)| Claim { saved, epoch, combat, field, capture })
}

fn same_capture(left: &crate::space::system::TerminalCapture, right: &crate::space::system::TerminalCapture) -> bool {
    left.position == right.position && left.position_generation == right.position_generation && left.previous_position == right.previous_position
        && left.membership == right.membership && left.condition_revision == right.condition_revision && left.condition_saved_revision == right.condition_saved_revision
        && left.shield == right.shield && left.armor_damage == right.armor_damage && left.hull_damage == right.hull_damage && left.sampled_at == right.sampled_at
}

async fn bounded<T>(label: &'static str, work: impl Future<Output = T>) -> T {
    match tokio::time::timeout(BOUND, work).await { Ok(value) => value, Err(_) => panic!("{label} exceeded its bound") }
}

async fn state(db: &crate::db::Db, item: i64) -> space_items::SpaceItem {
    bounded("space item", space_items::get(db, item)).await.unwrap().unwrap()
}

struct Observed { pending: bool, epoch: i64, receipt: bool }

async fn observed(db: &crate::db::Db, item: i64, deployment: i64) -> Observed {
    let row = bounded("space item", space_items::get(db, item)).await.unwrap();
    let receipt = bounded("receipt", space_items::receipt(db, deployment)).await.unwrap().is_some();
    match row { Some(row) => Observed { pending: row.pending_terminal.is_some(), epoch: row.terminal_epoch, receipt }, None => Observed { pending: false, epoch: -1, receipt } }
}

fn arm_commit(control: &CommitResultControl) -> CommitResultGate {
    control.arm_next_commit(Instant::now() + BOUND).unwrap()
}

async fn await_commit(gate: &mut CommitResultGate, rpc: Pin<&mut impl Future<Output = Result<(), CallError>>>, label: &'static str) {
    let deadline = Instant::now() + BOUND;
    let mut rpc = rpc;
    tokio::select! {
        biased;
        result = rpc.as_mut() => panic!("{label} finished before its commit: {result:?}"),
        entered = gate.committed() => { entered.expect(label); }
        _ = tokio::time::sleep_until(deadline) => panic!("{label} was not committed"),
    }
}
fn receipt_matches(envelope: &PendingTerminal, receipt: &space_items::TerminalReceipt) -> bool {
    let fact = serde_json::to_value(&envelope.fact).expect("terminal fact");
    let same = |key: &str, value: &serde_json::Value| fact.get(key) == Some(value);
    same("deployment_id", &serde_json::json!(receipt.deployment_id)) && same("item_id", &serde_json::json!(receipt.item_id))
        && same("operation_revision", &serde_json::json!(receipt.operation_revision)) && same("format_version", &serde_json::json!(receipt.format_version))
        && same("terminal_kind", &serde_json::json!(receipt.terminal_kind)) && same("type_id", &serde_json::json!(receipt.type_id))
        && same("source_owner_id", &serde_json::json!(receipt.source_owner_id)) && same("source_location_id", &serde_json::json!(receipt.source_location_id))
        && same("source_flag_id", &serde_json::json!(receipt.source_flag_id)) && same("policy_namespace", &serde_json::json!(receipt.policy_namespace))
        && same("policy_version", &serde_json::json!(receipt.policy_version)) && same("occurred_at", &serde_json::json!(receipt.occurred_at))
        && same("actor_character_id", &serde_json::json!(receipt.actor_character_id)) && same("destination_owner_id", &serde_json::json!(receipt.destination_owner_id))
        && same("destination_location_id", &serde_json::json!(receipt.destination_location_id)) && same("destination_flag_id", &serde_json::json!(receipt.destination_flag_id))
        && same("expected_expires_at", &serde_json::json!(receipt.expected_expires_at))
}

async fn row(db: &crate::db::Db, item: i64) -> (i64, i32, i64, bool, i64) {
    let item = bounded("item", load_items(db, ItemQuery::Id(item))).await.unwrap().pop().expect("physical item");
    (item.location_id, item.flag_id, item.owner_id, item.singleton, item.quantity)
}

async fn receipts(db: &crate::db::Db, deployment: i64) -> i64 {
    bounded("receipts", db.query_one("SELECT count(*)::bigint AS count FROM game.deployable_terminal_receipts WHERE deployment_id=$1", &[&deployment])).await.unwrap().get("count")
}

async fn moves(db: &crate::db::Db, item: i64) -> i64 {
    bounded("moves", db.query_one("SELECT count(*)::bigint AS count FROM game.progress_events WHERE kind='ItemsMoved' AND (payload->'ItemsMoved'->>'item_id')::bigint=$1", &[&item])).await.unwrap().get("count")
}

async fn job_payload(db: &crate::db::Db, deployment: i64, operation: i64) -> String {
    bounded("payload", db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&jobs::id(deployment, operation)])).await.unwrap().get("payload")
}

async fn fence(db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, item: i64, deployment: i64, saved: i64, epoch: i64, phase: &str, owner: i64, system: i64, type_id: i32) {
    let phase = phase.to_owned();
    let sde = std::sync::Arc::clone(sde);
    bounded("fence", db.transaction(|tx, _: &mut ()| {
        let sde = std::sync::Arc::clone(&sde);
        let phase = phase.clone();
        Box::pin(async move {
            let requests = vec![LockRequest { item_id: item, strength: LockStrength::Update }];
            infinity_service::items::custody::lock_items(tx, &sde, &requests, &[item]).await.map_err(|error| infinity_storage::Error::Progress(anyhow::anyhow!("{error:?}")))?;
            let _ = space_items::lock(tx, item).await?;
            assert!(space_items::fence_unprepared(tx, item, deployment, saved, epoch, epoch + 1, &phase, owner, system, type_id).await?);
            Ok::<(), infinity_storage::Error>(())
        })
    }, |value, ()| async move { Ok(value) })).await.unwrap();
}

async fn drive(world: &crate::space::World, system: i64, item: i64, combat: u64, membership: u64) -> bool {
    world.with(system, move |actor| {
        let mut selected = None;
        let mut others = Vec::new();
        for (ship, pending) in actor.claim_pending_combat() {
            match pending {
                PendingCombat::Transition { token, generation, callback, .. } if ship == item && token == combat && generation == membership => selected = Some(callback),
                PendingCombat::Transition { token, generation, .. } | PendingCombat::Dying { token, generation, .. } | PendingCombat::ArrivalAction { token, generation, .. } => others.push((ship, token, generation)),
            }
        }
        for (ship, token, generation) in others { actor.release_pending_combat(ship, token, generation); }
        let Some(callback) = selected else { return false };
        actor.try_defer(callback())
    }).await.unwrap()
}

async fn health(db: &crate::db::Db, item: i64) -> (f64, f64, f64, i64) {
    let row = bounded("health", db.query_one("SELECT shield.value AS shield, armor.value AS armor, hull.value AS hull, shield.updated_at AS at FROM game.item_attributes shield JOIN game.item_attributes armor ON armor.item_id=shield.item_id JOIN game.item_attributes hull ON hull.item_id=shield.item_id WHERE shield.item_id=$1 AND shield.attribute_id=$2 AND armor.attribute_id=$3 AND hull.attribute_id=$4", &[&item, &infinity_core::consts::dogma::ATTR_SHIELD_CHARGE, &infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE, &infinity_core::consts::dogma::ATTR_HULL_DAMAGE])).await.unwrap();
    (row.get("shield"), row.get("armor"), row.get("hull"), row.get("at"))
}

async fn finish(fixture: Fixture, deployment: i64, item: i64) {
    for prefix in [
        format!("deployable-terminal/{deployment}/"),
        format!("deployable-lifecycle/{deployment}/"),
        format!("deployable-lifecycle/expiry/{deployment}/"),
    ] {
        fixture.db.execute("DELETE FROM game.jobs WHERE starts_with(job_id, $1)", &[&prefix]).await.unwrap();
    }
    fixture.db.execute("DELETE FROM game.deployable_terminal_receipts WHERE deployment_id=$1", &[&deployment]).await.unwrap();
    fixture.db.execute("DELETE FROM game.space_item_state WHERE deployment_id=$1", &[&deployment]).await.unwrap();
    fixture.db.execute("DELETE FROM game.progress_events WHERE kind='ItemsMoved' AND (payload->'ItemsMoved'->>'item_id')::bigint=$1", &[&item]).await.unwrap();
    fixture.cleanup().await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn native_drop_scoops_one_unanchored_root_once() {
    start_content_host().await;
    let (mut fixture, type_id) = open(None).await;
    let item = native_drop(&mut fixture, type_id, None).await;
    let before = state(&fixture.db, item).await;
    let canonical = fixture.world.with(fixture.system, move |system| system.combat_health_scalars(item)).await.unwrap().expect("canonical condition");
    let position = fixture.world.with(fixture.system, move |system| system.ball(item).map(|ball| ball.pos)).await.unwrap().expect("deployed ball");
    let (deployment, saved, epoch, operation, system, ship, owner) = (before.deployment_id, before.revision, before.terminal_epoch, before.revision + 1, fixture.system, fixture.ship, fixture.owner);
    let moves_before = moves(&fixture.db, item).await;
    let (db, world) = (fixture.db.clone(), Arc::clone(&fixture.world));
    let (controlled, control) = fixture.client.db.with_commit_result_control();
    fixture.client.db = controlled;
    let outcome = crate::tests::catch_scenario(async {
        let rpc = native_scoop(&mut fixture.client, system, item);
        tokio::pin!(rpc);
        let mut classification = arm_commit(&control);
        await_commit(&mut classification, rpc.as_mut(), "classification").await;
        let admitted = claim(&world, system, item, deployment, operation).await.expect("admitted claim");
        assert_eq!((admitted.saved, admitted.epoch, admitted.capture.position), (saved, epoch, position));
        let classed = observed(&db, item, deployment).await;
        assert!(!classed.pending && classed.epoch == epoch && !classed.receipt);
        let mut prepared = arm_commit(&control);
        classification.deliver().await.unwrap();
        await_commit(&mut prepared, rpc.as_mut(), "prepare").await;
        let persisted = health(&fixture.db, item).await;
        assert_eq!((persisted.0, persisted.1, persisted.2, persisted.3 > 0), (canonical.1[0], canonical.1[1], canonical.1[2], true));
        let pending = state(&db, item).await;
        assert_eq!((pending.revision, pending.terminal_epoch, pending.phase.as_str(), pending.expires_at), (operation, epoch + 1, before.phase.as_str(), before.expires_at));
        let envelope: PendingTerminal = serde_json::from_value(pending.pending_terminal.clone().expect("pending envelope")).unwrap();
        let stored = job_payload(&db, deployment, operation).await;
        let attempt: Attempt = serde_json::from_str(&stored).unwrap();
        assert_eq!(attempt.fact, envelope.fact);
        assert_eq!(attempt.expected_epoch, pending.terminal_epoch);
        assert_eq!(envelope.phase, pending.phase);
        assert_eq!(envelope.expires_at, pending.expires_at);
        let fact = serde_json::to_value(&envelope.fact).unwrap();
        assert_eq!(fact, serde_json::json!({"deployment_id": deployment, "item_id": item, "operation_revision": operation, "format_version": space_items::TERMINAL_FORMAT_VERSION, "terminal_kind": "Scoop", "type_id": i64::from(type_id), "source_owner_id": owner, "source_location_id": system, "source_flag_id": 0, "policy_namespace": before.policy_namespace, "policy_version": before.policy_version, "occurred_at": fact["occurred_at"], "actor_character_id": owner, "destination_owner_id": owner, "destination_location_id": ship, "destination_flag_id": i64::from(FLAG_CARGO), "expected_expires_at": null}));
        assert!(fact["occurred_at"].as_i64().is_some_and(|at| at > 0));
        prepared.deliver().await.unwrap();
        rpc.await.unwrap();
        assert_eq!(row(&db, item).await, (ship, FLAG_CARGO, owner, true, 1));
        assert!(space_items::get(&db, item).await.unwrap().is_none());
        let receipt = space_items::receipt(&db, deployment).await.unwrap().expect("receipt");
        assert!(receipt_matches(&envelope, &receipt));
        assert_eq!((receipts(&db, deployment).await, moves(&db, item).await), (1, moves_before + 1));
        assert!(claim(&world, system, item, deployment, operation).await.is_none());
    }).await;
    if let Err(panic) = outcome { finish(fixture, deployment, item).await; std::panic::resume_unwind(panic); }
    finish(fixture, deployment, item).await;
}
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn original_candidate_keeps_fact_through_lost_prepare_and_receipt() {
    start_content_host().await;
    owned_case(original_candidate_scenario).await;
}

async fn original_candidate_scenario(mut fixture: Fixture, type_id: i32, mobile_tx: MobileSender) {
    let item = native_drop(&mut fixture, type_id, Some(&mobile_tx)).await;
    let before = state(&fixture.db, item).await;
    mobile_tx.send((item, Some((before.deployment_id, before.revision + 1)))).unwrap();
    let (deployment, saved, epoch, operation, system) = (before.deployment_id, before.revision, before.terminal_epoch, before.revision + 1, fixture.system);
    let (db, world, sde, owner) = (fixture.db.clone(), Arc::clone(&fixture.world), fixture.sde.clone(), fixture.owner);
    let (controlled, control) = fixture.client.db.with_commit_result_control();
    fixture.client.db = controlled;
    let admitted = infinity_core::time::filetime_now();
    let outcome = crate::tests::catch_scenario(async {
        let rpc = native_scoop(&mut fixture.client, system, item);
        tokio::pin!(rpc);
        let mut gate = arm_commit(&control);
        await_commit(&mut gate, rpc.as_mut(), "classification").await;
        let classed = observed(&db, item, deployment).await;
        assert!(!classed.pending && classed.epoch == epoch);
        let original = claim(&world, system, item, deployment, operation).await.unwrap();
        let captured_health = (original.capture.shield, original.capture.armor_damage, original.capture.hull_damage, original.capture.sampled_at);
        fence(&db, &sde, item, deployment, saved, epoch, &before.phase, owner, system, type_id).await;
        assert!(world.with(system, { let field = original.field.clone(); move |actor| actor.adopt_terminal_epoch(item, deployment, operation, epoch, epoch + 1, original.combat, &field) }).await.unwrap());
        let mut proof = arm_commit(&control);
        gate.deliver().await.unwrap();
        await_commit(&mut proof, rpc.as_mut(), "prepared proof").await;
        let proved = observed(&db, item, deployment).await;
        assert!(!proved.pending && proved.epoch == epoch + 1 && !proved.receipt);
        proof.deliver().await.unwrap();
        assert!(rpc.await.is_err());
        let retained = claim(&world, system, item, deployment, operation).await.expect("original claim");
        assert!(same_capture(&retained.capture, &original.capture));
        assert_eq!((retained.combat, Arc::ptr_eq(&retained.field, &original.field)), (original.combat, true));
        let callback_closed = infinity_core::time::filetime_now();
        if !drive(&world, system, item, original.combat, original.capture.membership).await { assert!(claim(&world, system, item, deployment, operation).await.is_some()); }
        let mut callback_gate = arm_commit(&control);
        bounded("callback classification", callback_gate.committed()).await.unwrap();
        let callback_stage = observed(&db, item, deployment).await;
        assert!(!callback_stage.pending && callback_stage.epoch == epoch + 1);
        let mut prepare_gate = arm_commit(&control);
        callback_gate.deliver().await.unwrap();
        bounded("callback prepare", prepare_gate.committed()).await.unwrap();
        let prepared_stage = observed(&db, item, deployment).await;
        assert!(prepared_stage.pending && prepared_stage.epoch == epoch + 2);
        let pending = state(&db, item).await;
        let envelope: PendingTerminal = serde_json::from_value(pending.pending_terminal.clone().unwrap()).unwrap();
        assert!(serde_json::to_value(&envelope.fact).unwrap()["occurred_at"].as_i64().is_some_and(|at| at >= admitted && at <= callback_closed));
        let stored = job_payload(&db, deployment, operation).await;
        let attempt: Attempt = serde_json::from_str(&stored).unwrap();
        assert_eq!(attempt.fact, envelope.fact);
        let mut proof_gate = arm_commit(&control);
        prepare_gate.lose_result().await.unwrap();
        bounded("prepared proof", proof_gate.committed()).await.unwrap();
        let proof_stage = observed(&db, item, deployment).await;
        assert!(proof_stage.pending && proof_stage.epoch == attempt.expected_epoch && !proof_stage.receipt);
        assert_eq!(job_payload(&db, deployment, operation).await, stored);
        let mut classified_gate = arm_commit(&control);
        proof_gate.deliver().await.unwrap();
        bounded("prepared classification", classified_gate.committed()).await.unwrap();
        let classified = state(&db, item).await;
        assert_eq!(classified.terminal_epoch, attempt.expected_epoch);
        assert_eq!(serde_json::from_value::<PendingTerminal>(classified.pending_terminal.unwrap()).unwrap(), envelope);
        assert_eq!(job_payload(&db, deployment, operation).await, stored);
        assert!(space_items::receipt(&db, deployment).await.unwrap().is_none());
        let mut terminal_gate = arm_commit(&control);
        classified_gate.deliver().await.unwrap();
        bounded("receipt", terminal_gate.committed()).await.unwrap();
        let terminal_stage = observed(&db, item, deployment).await;
        assert!(terminal_stage.receipt);
        let receipt = space_items::receipt(&db, deployment).await.unwrap().unwrap();
        assert!(receipt_matches(&envelope, &receipt));
        terminal_gate.lose_result().await.unwrap();
        bounded("finalizer", async { while claim(&world, system, item, deployment, operation).await.is_some() { tokio::task::yield_now().await; } }).await;
        assert_eq!(health(&db, item).await, captured_health);
    }).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn prepared_destination_refusal_reconciles_original_payload() {
    start_content_host().await;
    owned_case(refusal::prepared_destination_scenario).await;
}
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn dropped_listener_after_admission_keeps_independent_worker() {
    start_content_host().await;
    owned_case(dropped_listener_scenario).await;
}

async fn dropped_listener_scenario(mut fixture: Fixture, type_id: i32, mobile_tx: MobileSender) {
    let item = native_drop(&mut fixture, type_id, Some(&mobile_tx)).await;
    let before = state(&fixture.db, item).await;
    mobile_tx.send((item, Some((before.deployment_id, before.revision + 1)))).unwrap();
    let (deployment, operation, system) = (before.deployment_id, before.revision + 1, fixture.system);
    let (db, world) = (fixture.db.clone(), Arc::clone(&fixture.world));
    let (controlled, control) = fixture.client.db.with_commit_result_control();
    fixture.client.db = controlled;
    let outcome = crate::tests::catch_scenario(async {
        let mut rpc = Box::pin(native_scoop(&mut fixture.client, system, item));
        let mut gate = arm_commit(&control);
        await_commit(&mut gate, rpc.as_mut(), "classification").await;
        let stage = observed(&db, item, deployment).await;
        assert!(!stage.pending && !stage.receipt);
        drop(rpc);
        gate.deliver().await.unwrap();
        bounded("independent receipt", async { while space_items::receipt(&db, deployment).await.unwrap().is_none() { tokio::task::yield_now().await; } }).await;
        assert!(claim(&world, system, item, deployment, operation).await.is_none());
    }).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn contradictory_pending_keeps_original_candidate() {
    start_content_host().await;
    owned_case(contradictory_pending_scenario).await;
}

async fn contradictory_pending_scenario(mut fixture: Fixture, type_id: i32, mobile_tx: MobileSender) {
    let item = native_drop(&mut fixture, type_id, Some(&mobile_tx)).await;
    let child: i64 = fixture.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,jump_clone_id) VALUES (1,$1,$2,0,1,true,$2) RETURNING item_id", &[&fixture.owner, &item]).await.unwrap().get("item_id");
    assert!(inventory::has_clone_child(&fixture.db, &[item]).await.unwrap());
    assert!(native_scoop(&mut fixture.client, fixture.system, item).await.is_err());
    fixture.db.execute("DELETE FROM game.items WHERE item_id=$1", &[&child]).await.unwrap();
    let before = state(&fixture.db, item).await;
    mobile_tx.send((item, Some((before.deployment_id, before.revision + 1)))).unwrap();
    let (deployment, operation, system) = (before.deployment_id, before.revision + 1, fixture.system);
    let (db, world) = (fixture.db.clone(), Arc::clone(&fixture.world));
    let (controlled, control) = fixture.client.db.with_commit_result_control();
    fixture.client.db = controlled;
    let outcome = crate::tests::catch_scenario(async {
        let rpc = native_scoop(&mut fixture.client, system, item);
        tokio::pin!(rpc);
        let mut classed = arm_commit(&control);
        await_commit(&mut classed, rpc.as_mut(), "classification").await;
        let original = claim(&world, system, item, deployment, operation).await.unwrap();
        let mut prepared = arm_commit(&control);
        classed.deliver().await.unwrap();
        await_commit(&mut prepared, rpc.as_mut(), "prepare").await;
        let prepared_stage = observed(&db, item, deployment).await;
        assert!(prepared_stage.pending);
        let captured = state(&db, item).await;
        let stored = job_payload(&db, deployment, operation).await;
        let versions = infinity_storage::dao::items::positions::versions(&db, &[item], system).await.unwrap();
        let root = world.with(system, move |actor| actor.deployable_snapshot(&versions)).await.unwrap().into_iter().find(|root| root.item_id == item).expect("pending root");
        let locked = space_items::lock(&db, item).await.unwrap().unwrap();
        let sources = infinity_storage::dao::items::parent_locks::capture(&db, &[item]).await.unwrap();
        assert_eq!(crate::space::system::persistence::excluded(std::slice::from_ref(&root), std::slice::from_ref(&locked), &sources).len(), 1);
        let altered = stored.replace("Scoop", "Destroyed");
        db.execute("UPDATE game.jobs SET payload=$2 WHERE job_id=$1", &[&jobs::id(deployment, operation), &altered]).await.unwrap();
        let mut unknown = arm_commit(&control);
        prepared.deliver().await.unwrap();
        await_commit(&mut unknown, rpc.as_mut(), "contradictory proof").await;
        let unknown_stage = observed(&db, item, deployment).await;
        assert!(unknown_stage.pending && unknown_stage.epoch == captured.terminal_epoch);
        unknown.deliver().await.unwrap();
        assert!(rpc.await.is_err());
        let retained = claim(&world, system, item, deployment, operation).await.expect("retained candidate");
        assert_eq!((retained.combat, Arc::ptr_eq(&retained.field, &original.field)), (original.combat, true));
        assert!(space_items::receipt(&db, deployment).await.unwrap().is_none());
    }).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn historical_runner_acks_captured_job_without_another_move() {
    start_content_host().await;
    owned_case(historical_runner_scenario).await;
}

async fn historical_runner_scenario(mut fixture: Fixture, type_id: i32, mobile_tx: MobileSender) {
    let item = native_drop(&mut fixture, type_id, Some(&mobile_tx)).await;
    let before = state(&fixture.db, item).await;
    mobile_tx.send((item, Some((before.deployment_id, before.revision + 1)))).unwrap();
    let station = fixture.sde.map.stations().find(|station| station.solar_system_id == Some(fixture.system)).expect("station in the legal system").station_id;
    let (deployment, operation, system) = (before.deployment_id, before.revision + 1, fixture.system);
    let (db, world) = (fixture.db.clone(), Arc::clone(&fixture.world));
    let (controlled, control) = fixture.client.db.with_commit_result_control();
    fixture.client.db = controlled;
    let (shutdown, receiver) = tokio::sync::watch::channel(false);
    let outcome = crate::tests::catch_scenario(async {
        let rpc = native_scoop(&mut fixture.client, system, item);
        tokio::pin!(rpc);
        let mut classed = arm_commit(&control);
        await_commit(&mut classed, rpc.as_mut(), "classification").await;
        let mut prepared = arm_commit(&control);
        classed.deliver().await.unwrap();
        await_commit(&mut prepared, rpc.as_mut(), "prepare").await;
        let prepared_stage = observed(&db, item, deployment).await;
        assert!(prepared_stage.pending);
        let captured = job_payload(&db, deployment, operation).await;
        let pending = state(&db, item).await;
        let envelope: PendingTerminal = serde_json::from_value(pending.pending_terminal.unwrap()).unwrap();
        let attempt: Attempt = serde_json::from_str(&captured).unwrap();
        assert_eq!(attempt.fact, envelope.fact);
        prepared.deliver().await.unwrap();
        rpc.await.unwrap();
        let receipt = space_items::receipt(&db, deployment).await.unwrap().unwrap();
        assert!(receipt_matches(&envelope, &receipt));
        db.execute("UPDATE game.items SET location_id=$2, flag_id=$3 WHERE item_id=$1", &[&item, &station, &infinity_core::consts::FLAG_HANGAR]).await.unwrap();
        let runner = crate::scheduler::runner::start(db.clone(), Arc::clone(&world), crate::services::scheduler_registrations(), infinity_config::scheduler::SchedulerConfig { poll_secs: 1, ..Default::default() }, receiver).unwrap();
        crate::scheduler::wake();
        bounded("runner ack", async { while db.query_opt("SELECT 1 FROM game.jobs WHERE job_id=$1", &[&jobs::id(deployment, operation)]).await.unwrap().is_some() { tokio::task::yield_now().await; } }).await;
        let _ = shutdown.send(true);
        bounded("runner join", runner).await.unwrap();
        assert_eq!((row(&db, item).await.0, receipts(&db, deployment).await, moves(&db, item).await), (station, 1, 1));
    }).await;
    if let Err(panic) = outcome { let _ = shutdown.send(true); std::panic::resume_unwind(panic); }
}


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn cold_job_uses_current_epoch_after_owner_runtime_stops() {
    start_content_host().await;
    use crate::services::tests::fixture;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel();
    let producer = cold_runtime(move || async move {
            let (mut fixture, type_id) = open(None).await;
            let scalar = fixture::Fixture { account: fixture.account, character: fixture.owner };
            keys_tx.send((scalar, None)).unwrap();
            let item = native_drop(&mut fixture, type_id, None).await;
            let before = state(&fixture.db, item).await;
            let (deployment, operation, system, ship) = (before.deployment_id, before.revision + 1, fixture.system, fixture.ship);
            let pilot = fixture.world.with(system, move |actor| actor.ball(ship).cloned()).await.unwrap().unwrap();
            keys_tx.send((scalar, Some((item, deployment, operation)))).unwrap();
            let (controlled, control) = fixture.client.db.with_commit_result_control();
            fixture.client.db = controlled;
            let rpc = native_scoop(&mut fixture.client, system, item);
            tokio::pin!(rpc);
            let mut classified = arm_commit(&control);
            await_commit(&mut classified, rpc.as_mut(), "classification").await;
            let mut prepared = arm_commit(&control);
            classified.deliver().await.unwrap();
            await_commit(&mut prepared, rpc.as_mut(), "prepare").await;
            let row = state(&fixture.db, item).await;
            assert!(row.pending_terminal.is_some());
            let payload = job_payload(&fixture.db, deployment, operation).await;
            (prepared, item, deployment, operation, system, ship, payload, before, pilot)
    }).await;
    let (scalar, mut mobile) = keys_rx.recv().unwrap();
    for (_, captured) in keys_rx.try_iter() { if captured.is_some() { mobile = captured; } }
    let cleanup_db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut mobile = mobile;
    let outcome = crate::tests::catch_scenario(async {
        let (gate, item, deployment, operation, system, ship, payload, before, pilot) = producer.unwrap();
        drop(gate);
        mobile = Some((item, deployment, operation));
        let (job, successor_id) = cold_runtime(move || async move {
                let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
                let sde = crate::tests::shared_sde(&db).await;
                let (controlled, control) = db.with_commit_result_control();
                let world = crate::space::World::new(controlled, sde.clone(), 1);
                assert_eq!(world.with(system, |_| ()).await, None);
                let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
                world.register_pilot(scalar.character, tx);
                let original: Attempt = serde_json::from_str(&payload).unwrap();
                let epoch = match crate::services::ship::deployables::terminal::reconcile(&db, &sde, &original).await.unwrap() {
                    crate::services::ship::deployables::terminal::Disposition::RetryReady { expected_epoch } => expected_epoch,
                    other => panic!("expected fence, got {other:?}"),
                };
                assert!(epoch > original.expected_epoch);
                let job = infinity_storage::jobs::Job { id: jobs::id(deployment, operation), kind: jobs::KIND.into(), due_at: 0, payload: payload.clone() };
                let mut gate = arm_commit(&control);
                let loading = tokio::spawn({ let world = world.clone(); async move { world.system(system).await } });
                loop {
                    bounded("cold recovery commit", gate.committed()).await.unwrap();
                    let current = observed(&db, item, deployment).await;
                    assert_eq!(world.with(system, |_| ()).await, None);
                    assert_eq!(job_payload(&db, deployment, operation).await, payload);
                    if current.receipt {
                        assert!(!current.pending);
                        assert_eq!(row(&db, item).await.0, ship);
                        assert_eq!((receipts(&db, deployment).await, moves(&db, item).await), (1, 1));
                        assert!(notices.try_recv().is_err(), "commit gate must still fence notification dispatch");
                        break;
                    }
                    assert!(current.pending && current.epoch == epoch);
                    assert_eq!(row(&db, item).await.0, system);
                    let next = arm_commit(&control);
                    gate.deliver().await.unwrap();
                    gate = next;
                }
                assert_eq!(world.with(system, |_| ()).await, None);
                db.execute("UPDATE game.characters SET ship_id=NULL WHERE character_id=$1", &[&scalar.character]).await.unwrap();
                jobs::handle(db.clone(), world.clone(), job.clone()).await.unwrap();
                db.execute("UPDATE game.characters SET ship_id=$2 WHERE character_id=$1", &[&scalar.character, &ship]).await.unwrap();
                assert_eq!(world.with(system, |_| ()).await, None);
                assert_eq!(row(&db, item).await.0, ship);
                assert_eq!((receipts(&db, deployment).await, moves(&db, item).await), (1, 1));
                assert!(space_items::insert(&db, &before).await.unwrap());
                assert!(jobs::handle(db.clone(), world.clone(), job.clone()).await.is_err());
                assert_eq!(world.with(system, |_| ()).await, None);
                db.execute("DELETE FROM game.space_item_state WHERE item_id=$1", &[&item]).await.unwrap();
                assert_eq!(job_payload(&db, deployment, operation).await, payload);
                let station = sde.map.stations().next().unwrap().station_id;
                db.execute("UPDATE game.items SET location_id=$2, flag_id=$3 WHERE item_id=$1", &[&item, &station, &infinity_core::consts::FLAG_HANGAR]).await.unwrap();
                jobs::handle(db.clone(), world.clone(), job.clone()).await.unwrap();
                assert_eq!((row(&db, item).await.0, receipts(&db, deployment).await, moves(&db, item).await), (station, 1, 1));
                gate.deliver().await.unwrap();
                bounded("cold publication", loading).await.unwrap().unwrap();
                let moved = infinity_service::items::load_items(&db, world.sde(), ItemQuery::Id(item)).await.unwrap().pop().unwrap();
                let committed = infinity_storage::dao::items::loading::Item { location_id: ship, flag_id: FLAG_CARGO, ..moved };
                let expected = vec![infinity_service::items::item_row(&committed),
                    infinity_service::items::item_change_dict([(infinity_core::consts::IX_LOCATION_ID, Value::Int(system)),
                        (infinity_core::consts::IX_FLAG, Value::Int(0))]), Value::None];
                assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(event, args)| event == "OnItemChange" && args == expected),
                    "cold terminal recovery must deliver its original scoop payload after commit");
                assert_eq!(world.with(system, move |actor| actor.contains(item)).await, Some(false));
                db.execute("UPDATE game.items SET location_id=$2, flag_id=$3 WHERE item_id=$1", &[&item, &ship, &FLAG_CARGO]).await.unwrap();
                world.add_ship(system, pilot).await.unwrap();
                let fit = crate::services::fit::Fit::load(&db, sde.clone(), scalar.character, ship).await.unwrap();
                let seed = crate::services::combat::prepare_condition_with_fit(&db, ship, &fit.dogma).await.unwrap();
                world.with(system, move |actor| actor.install_condition(ship, seed.into_condition(), fit)).await.unwrap();
                let cfg = Arc::new(infinity_config::Config::default());
                let login = crate::handshake::Login { user_id: scalar.account, user_name: "fixture".into(), role: 0, client_id: scalar.character, session_id: scalar.character, language_id: "EN".into() };
                let (_listener, _peer, mut client) = crate::services::tests::connected_client(db.clone(), sde, world.clone(), cfg, login).await;
                client.session.apply(vec![("charid", Value::Int(scalar.character)), ("corpid", Value::Int(1)),
                    ("shipid", Value::Int(ship)), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
                world.register_pilot(scalar.character, client.notify_tx.clone());
                assert_eq!(native_drop_item(&mut client, system, item).await, item);
                let successor = state(&db, item).await;
                let successor_id = successor.deployment_id;
                assert_ne!(successor_id, deployment);
                jobs::handle(db.clone(), world.clone(), job.clone()).await.unwrap();
                assert_eq!(world.with(system, move |actor| actor.deployable(item).map(|row| row.deployment_id)).await, Some(Some(successor_id)));
                db.execute("UPDATE game.space_item_state SET phase='anchored' WHERE item_id=$1 AND deployment_id=$2", &[&item, &successor_id]).await.unwrap();
                (job, successor_id)
        }).await.unwrap();
        let job = cold_runtime(move || async move {
            let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
            let sde = crate::tests::shared_sde(&db).await;
            let world = crate::space::World::new(db.clone(), sde, 1);
            world.system(system).await.unwrap();
            let generation = world.with(system, move |actor| {
                let row = actor.deployable(item).unwrap();
                assert_eq!(row.deployment_id, successor_id);
                row.generation.clone()
            }).await.unwrap();
            let condition = world.with(system, move |actor| {
                assert!(actor.contains(item) && actor.interdicted(item));
                actor.combat_condition_snapshot(item).unwrap().single().unwrap().clone()
            }).await.unwrap();
            jobs::handle(db.clone(), world.clone(), job.clone()).await.unwrap();
            let same = world.with(system, move |actor| {
                let row = actor.deployable(item).unwrap();
                let matches = row.deployment_id == successor_id && Arc::ptr_eq(&row.generation, &generation);
                let snapshot = actor.combat_condition_snapshot(item).unwrap();
                let after = snapshot.single().unwrap();
                matches && actor.contains(item) && actor.interdicted(item)
                    && after.now == condition.now && after.stats.max == condition.stats.max && after.shield_at == condition.shield_at
            }).await.unwrap();
            assert!(same);
            assert_eq!(space_items::get(&db, item).await.unwrap().unwrap().deployment_id, successor_id);
            db.execute("DELETE FROM game.space_item_state WHERE item_id=$1", &[&item]).await.unwrap();
            db.execute("DELETE FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
            job
        }).await.unwrap();
        cold_runtime(move || async move {
            let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
            let sde = crate::tests::shared_sde(&db).await;
            let world = crate::space::World::new(db.clone(), sde, 1);
            jobs::handle(db.clone(), world.clone(), job).await.unwrap();
            world.system(system).await.unwrap();
            assert_eq!(world.with(system, move |actor| actor.contains(item)).await, Some(false));
            assert_eq!((receipts(&db, deployment).await, moves(&db, item).await), (1, 1));
        }).await.unwrap();
    }).await;
    cleanup_cold(&cleanup_db, scalar, mobile.map(|(item, deployment, operation)| (item, Some((deployment, operation)))), outcome).await;
}


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn cold_install_requires_exact_canonical_survivor() {
    start_content_host().await;
    use crate::services::tests::fixture;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel();
    let producer = cold_runtime(move || async move {
            let (mut fixture, type_id) = open(None).await;
            let scalar = fixture::Fixture { account: fixture.account, character: fixture.owner };
            keys_tx.send((scalar, None)).unwrap();
            let item = native_drop(&mut fixture, type_id, None).await;
            let state = state(&fixture.db, item).await;
            keys_tx.send((scalar, Some((item, state.deployment_id, state.revision + 1)))).unwrap();
            fixture.set(item, infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE, 1.0).await;
            fixture.set(item, infinity_core::consts::dogma::ATTR_HULL_DAMAGE, 2.0).await;
            fixture.set(item, infinity_core::consts::dogma::ATTR_SHIELD_CHARGE, 0.0).await;
            fixture.db.execute("UPDATE game.space_item_state SET phase='anchored' WHERE item_id=$1", &[&item]).await.unwrap();
            let position = fixture.db.query_one("SELECT x,y,z FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
            (item, state.deployment_id, fixture.system, state.policy_version, type_id,
                [position.get::<_, f64>("x"), position.get::<_, f64>("y"), position.get::<_, f64>("z")])
    }).await;
    let (scalar, mut mobile) = keys_rx.recv().unwrap();
    for (_, captured) in keys_rx.try_iter() { if captured.is_some() { mobile = captured; } }
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let outcome = crate::tests::catch_scenario(async {
        let (item, _deployment, system, version, type_id, position) = producer.unwrap();
        cold_runtime(move || async move {
                let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
                let sde = crate::tests::shared_sde(&db).await;
                let world = crate::space::World::new(db.clone(), sde.clone(), 1);
                db.execute("UPDATE game.space_item_state SET policy_version=$2 WHERE item_id=$1", &[&item, &"missing-policy"]).await.unwrap();
                assert!(world.system(system).await.is_err());
                assert_eq!(world.with(system, |_| ()).await, None);
                assert!(space_items::get(&db, item).await.unwrap().is_some());
                db.execute("UPDATE game.space_item_state SET policy_version=$2 WHERE item_id=$1", &[&item, &version]).await.unwrap();
                db.execute("UPDATE game.space_item_state SET phase='anchoring' WHERE item_id=$1", &[&item]).await.unwrap();
                assert!(world.system(system).await.is_err());
                assert_eq!(world.with(system, |_| ()).await, None);
                db.execute("UPDATE game.space_item_state SET phase='anchored' WHERE item_id=$1", &[&item]).await.unwrap();
                let fit = crate::services::fit::Fit::for_space_type(sde, type_id, Vec::new());
                let expected = crate::services::combat::prepare_condition_with_fit(&db, item, &fit.dogma).await.unwrap().scalars();
                world.system(system).await.unwrap();
                let installed = world.with(system, move |actor| {
                    let ball = actor.ball(item).unwrap();
                    let position = ball.pos;
                    let phase = actor.deployable(item).unwrap().current.phase;
                    let field = actor.interdicted(item);
                    let snapshot = actor.combat_condition_snapshot(item).unwrap();
                    let condition = snapshot.single().unwrap();
                    (position, phase, field, condition.stats.max[1] - condition.now[1],
                        condition.stats.max[2] - condition.now[2], condition.now[0], condition.stats.max[0])
                }).await.unwrap();
                assert_eq!(installed.0, position);
                assert_eq!(installed.1, "anchored");
                assert!(installed.2);
                assert_eq!(installed.3, 1.0);
                assert_eq!(installed.4, 2.0);
                assert!(installed.5 >= expected.0 && installed.5 <= installed.6);
        }).await.unwrap();
    }).await;
    cleanup_cold(&db, scalar, mobile.map(|(item, deployment, operation)| (item, Some((deployment, operation)))), outcome).await;
}
