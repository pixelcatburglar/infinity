//! Native phase, expiry, destruction and recovery proofs.
//! They use the ship and dogma RPC adapters, the shared damage entry, the real
//! scheduler entries and existing fixtures. Every scenario runs in an owned
//! runtime so its live World is dropped before the fixture rows are deleted;
//! the cold-expiry case likewise does not claim elapsed days of live time.
use infinity_core::consts::{FILETIME_SECOND, FLAG_CARGO, GROUP_SOLAR_SYSTEM};
use marshal::Value;
use super::{native_drop, native_scoop, open, space_items, start_content_host, Fixture}; use infinity_service::call::Call;
use infinity_storage::dao::items::loading::{load_items, ItemQuery};
use crate::services::ship::deployables::jobs;
use crate::services::ship::anchor_fixture::grant_required_skills;

/// `(account, character, item, deployment, corporation)`; later messages merge.
type Keys = (i64, i64, i64, i64, i64);

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn native_anchor_then_damage_destroys_before_expiry() {
    start_content_host().await;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel();
    let result = super::runtime::cold_runtime(move || async move {
        let (mut fixture, type_id) = open(None).await;
        let (account, owner) = (fixture.account, fixture.owner);
        keys_tx.send((account, owner, 0, 0, 0)).unwrap();
        grant_required_skills(&fixture, type_id).await;
        let item = native_drop(&mut fixture, type_id, None).await;
        let before = stored(&fixture.db, item).await;
        keys_tx.send((account, owner, item, before.deployment_id, 0)).unwrap();
        assert!(before.expires_at > infinity_core::time::filetime_now());
        activate(&mut fixture, item, "anchorDrop").await;
        // `activate` returns only after the accepted anchoring claim is
        // published and `complete_phase_claim` clears the actor claim; the hit
        // below is the ordinary (non-forced) first lethal on the real root.
        let source = fixture.ship;
        let ship_type = fixture.world.with(fixture.system, move |s| s.ball(source).map(|ball| ball.type_id)).await.unwrap().unwrap();
        let facts = fixture.world.with(fixture.system, move |s| s.prepare_combat_source(
            source, None, None, Some(ship_type), infinity_service::facts::FactOrigin::Natural,
            crate::space::targeting::next_generation(), 1, 1, |_| true,
        )).await.unwrap().unwrap();
        let outcome = crate::services::combat::damage::apply_damage_guarded(
            &fixture.db, &fixture.world, fixture.system, item, [1e30; 4],
            crate::services::combat::damage::DamageSource { facts: Some(facts), ..Default::default() },
            false, |_| true,
        ).await.unwrap();
        assert!(outcome.as_ref().is_some_and(|outcome| outcome.lethal), "damage outcome: {outcome:?}");
        assert!(space_items::get(&fixture.db, item).await.unwrap().is_none());
        assert!(load_items(&fixture.db, ItemQuery::Id(item)).await.unwrap().is_empty());
        let receipt = terminal_receipt(&fixture.db, before.deployment_id).await.expect("destroyed receipt");
        assert_eq!(receipt.terminal_kind, "Destroyed");
        assert!(receipt.expected_expires_at.is_none());
        assert_eq!(receipt_count(&fixture.db, before.deployment_id).await, 1);
        // The real accepted expiry was still days away, so this was a lethal
        // loss, not an expiry that happened to look identical.
        assert!(before.expires_at > infinity_core::time::filetime_now());
    }).await;
    let (fixtures, item, deployment, corporation) = collect_keys(&keys_rx);
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    cleanup_live(&db, &fixtures, corporation, item, deployment, super::runtime::runtime_outcome(result)).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn native_anchor_lift_then_cold_expiry_deletes_once() {
    start_content_host().await;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel();
    let producer = super::runtime::cold_runtime(move || async move {
        let (mut fixture, type_id) = open(None).await;
        let (account, owner, system) = (fixture.account, fixture.owner, fixture.system);
        keys_tx.send((account, owner, 0, 0, system)).unwrap();
        grant_required_skills(&fixture, type_id).await;
        let item = native_drop(&mut fixture, type_id, None).await;
        let before = stored(&fixture.db, item).await;
        keys_tx.send((account, owner, item, before.deployment_id, system)).unwrap();
        // The real native manual phases and the real joint checkpoint.
        activate(&mut fixture, item, "anchorDrop").await;
        wait_delay(before.anchor_delay_ms).await;
        run_phase(&fixture, before.deployment_id).await;
        fixture.world.flush_positions().await.unwrap();
        assert_eq!(stored(&fixture.db, item).await.phase, "anchored");
        activate(&mut fixture, item, "anchorLift").await;
        wait_delay(before.anchor_delay_ms).await;
        run_phase(&fixture, before.deployment_id).await;
        fixture.world.flush_positions().await.unwrap();
        let after = stored(&fixture.db, item).await;
        assert_eq!(after.phase, "unanchored");
        assert!(after.expires_at > before.expires_at);
    }).await;
    let mut keys = keys_rx.recv().expect("fixture identities");
    for next in keys_rx.try_iter() { keys = next; }
    let (account, owner, item, deployment, system) = keys;
    let cleanup_db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let outcome = crate::tests::catch_scenario(async {
        producer.expect("producer runtime");
        assert!(item > 0 && deployment > 0, "the producer handed over its deployment");
        let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let _ = crate::tests::shared_sde(&db).await;
        let current = stored(&db, item).await;
        assert_eq!(current.deployment_id, deployment);
        assert_eq!(current.phase, "unanchored");
        assert!(current.pending_terminal.is_none());
        // The previous owner runtime is gone. Only this fixture's coherent
        // durable deadline moves; the expiry wakeup is repaired by the real
        // startup recovery, never by a live actor retaining the old deadline.
        let old_expiry = current.expires_at;
        let new_expiry = infinity_core::time::filetime_now() + 20 * FILETIME_SECOND;
        assert!(new_expiry > current.phase_ready_at && new_expiry > current.last_interaction_at);
        let updated = db.execute(
            "UPDATE game.space_item_state SET expires_at=$2 WHERE item_id=$1 AND deployment_id=$3 AND expires_at=$4 AND pending_terminal IS NULL",
            &[&item, &new_expiry, &deployment, &old_expiry],
        ).await.unwrap();
        assert_eq!(updated, 1);
        db.execute("DELETE FROM game.jobs WHERE job_id=$1", &[&jobs::expiry_id(deployment, old_expiry)]).await.unwrap();
        jobs::recover_deadlines(&db).await.unwrap();
        db.query_one("SELECT 1 FROM game.jobs WHERE job_id=$1", &[&jobs::expiry_id(deployment, new_expiry)]).await.unwrap();

        // Recover the due deployment into a live actor only far enough to run
        // the real expiry reservation. The commit gate keeps the shared
        // terminal at the prepared cut, so the physical deletion stays cold.
        let (gate, operation) = super::runtime::cold_runtime(move || async move {
            let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
            let sde = crate::tests::shared_sde(&db).await;
            let (controlled, control) = db.with_commit_result_control();
            let world = crate::space::World::new(controlled.clone(), sde, 1);
            world.system(system).await.unwrap();
            let wait = new_expiry.saturating_sub(infinity_core::time::filetime_now());
            if wait > 0 {
                let ms = infinity_core::time::ms_from_filetime_ticks(wait);
                tokio::time::sleep(std::time::Duration::from_millis(u64::try_from(ms).unwrap_or(0) + 100)).await;
            }
            let row = db.query_one("SELECT job_id, kind, due_at, payload FROM game.jobs WHERE job_id=$1", &[&jobs::expiry_id(deployment, new_expiry)]).await.unwrap();
            let job = infinity_storage::jobs::Job { id: row.get("job_id"), kind: row.get("kind"), due_at: row.get("due_at"), payload: row.get("payload") };
            let mut classified = control.arm_next_commit(tokio::time::Instant::now() + super::BOUND).unwrap();
            jobs::handle_lifecycle(controlled.clone(), world.clone(), job).await.unwrap();
            classified.committed().await.unwrap();
            let mut prepared = control.arm_next_commit(tokio::time::Instant::now() + super::BOUND).unwrap();
            classified.deliver().await.unwrap();
            prepared.committed().await.unwrap();
            let row = stored(&controlled, item).await;
            assert!(row.pending_terminal.is_some());
            (prepared, row.revision)
        }).await.expect("expiry admission runtime");
        drop(gate);
        let prepared = stored(&db, item).await;
        assert_eq!(prepared.revision, operation);
        assert!(prepared.pending_terminal.is_some());
        assert_eq!(prepared.expires_at, new_expiry);
        assert!(terminal_receipt(&db, deployment).await.is_none(), "the prepared cut was not completed live");

        // A genuinely cold runtime consumes the durable Expired terminal.
        super::runtime::cold_runtime(move || async move {
            let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
            let sde = crate::tests::shared_sde(&db).await;
            let world = crate::space::World::new(db.clone(), sde, 1);
            assert!(world.with(system, |_| ()).await.is_none(), "no live actor owns the source");
            let row = db.query_one("SELECT job_id, kind, due_at, payload FROM game.jobs WHERE job_id=$1", &[&jobs::id(deployment, operation)]).await.unwrap();
            let job = infinity_storage::jobs::Job { id: row.get("job_id"), kind: row.get("kind"), due_at: row.get("due_at"), payload: row.get("payload") };
            jobs::handle(db.clone(), world.clone(), job).await.unwrap();
            assert!(space_items::get(&db, item).await.unwrap().is_none());
            assert!(load_items(&db, ItemQuery::Id(item)).await.unwrap().is_empty());
            let receipt = terminal_receipt(&db, deployment).await.expect("expired receipt");
            assert_eq!(receipt.terminal_kind, "Expired");
            assert_eq!(receipt.expected_expires_at, Some(new_expiry));
            assert_eq!(receipt_count(&db, deployment).await, 1);
            assert!(world.with(system, |_| ()).await.is_none());
        }).await.expect("cold expiry runtime");
    }).await;
    let scalar = crate::services::tests::fixture::Fixture { account, character: owner };
    let mobile = (item > 0 && deployment > 0).then_some((item, Some((deployment, 0_i64))));
    super::runtime::cleanup_cold(&cleanup_db, scalar, mobile, outcome).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn corporation_member_scoops_foreign_deployment() {
    start_content_host().await;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel();
    let result = super::runtime::cold_runtime(move || async move {
        let (mut owner, type_id) = open(None).await;
        let (account, owner_id) = (owner.account, owner.owner);
        keys_tx.send((account, owner_id, 0, 0, 0)).unwrap();
        let item = native_drop(&mut owner, type_id, None).await;
        let before = stored(&owner.db, item).await;
        keys_tx.send((account, owner_id, item, before.deployment_id, 0)).unwrap();
        // A separate fixture allocates a real second pilot; separate fixtures
        // have separate Worlds, so its hull is installed into the owning actor.
        let mut member = Fixture::real_system().await;
        keys_tx.send((member.account, member.owner, 0, 0, 0)).unwrap();
        member.relocate_legal().await;
        join_owner_world(&owner, &member).await;
        let station = owner.sde.map.stations().next().expect("an SDE station").station_id;
        let corporation = crate::services::tests::fixture::create_corporation(&owner.db, owner.owner, station).await.unwrap();
        keys_tx.send((account, owner_id, 0, 0, corporation)).unwrap();
        crate::services::tests::fixture::assign_corporation(&owner.db, owner.owner, corporation, 0).await.unwrap();
        crate::services::tests::fixture::assign_corporation(&owner.db, member.owner, corporation, 0).await.unwrap();
        let cfg = std::sync::Arc::new(infinity_config::Config::default());
        let login = crate::handshake::Login { user_id: member.account, user_name: "member".into(), role: 0, client_id: member.owner, session_id: member.owner, language_id: "EN".into() };
        let (_listener, _peer, mut member_client) = crate::services::tests::connected_client(owner.db.clone(), owner.sde.clone(), owner.world.clone(), cfg, login).await;
        member_client.session.apply(vec![
            ("charid", Value::Int(member.owner)),
            ("shipid", Value::Int(member.ship)),
            ("corpid", Value::Int(corporation)),
            ("solarsystemid", Value::Int(owner.system)),
            ("solarsystemid2", Value::Int(owner.system)),
        ]);
        owner.world.register_pilot(member.owner, member_client.notify_tx.clone());
        let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        owner.world.register_pilot(member.owner, tx);
        native_scoop(&mut member_client, owner.system, item).await.unwrap();
        let moved = load_items(&owner.db, ItemQuery::Id(item)).await.unwrap().pop().expect("scooped item");
        assert_eq!((moved.location_id, moved.owner_id, moved.flag_id), (member.ship, owner.owner, FLAG_CARGO));
        let visible = infinity_service::items::enrich_item(&owner.sde, moved).unwrap();
        let expected = vec![infinity_service::items::item_row(&visible),
            infinity_service::items::item_change_dict([(infinity_core::consts::IX_LOCATION_ID, Value::Int(owner.system)),
                (infinity_core::consts::IX_FLAG, Value::Int(0))]), Value::None];
        assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(event, args)| event == "OnItemChange" && args == expected),
            "the acting corporation member receives the scoop notice even when item custody stays with its owner");
        let receipt = terminal_receipt(&owner.db, before.deployment_id).await.expect("scoop receipt");
        assert_eq!(receipt.terminal_kind, "Scoop");
        assert_eq!(receipt.actor_character_id, Some(member.owner));
        assert_eq!(receipt_count(&owner.db, before.deployment_id).await, 1);
        // This second hull and pilot were moved into the owning World, so
        // release that real ownership before the runtime and its Worlds end.
        let _ = owner.world.remove_ball(owner.system, member.ship).await;
        owner.world.unregister_pilot_generation(member.owner, None);
        owner.world.unobserve(member.owner);
    }).await;
    let (fixtures, item, deployment, corporation) = collect_keys(&keys_rx);
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    cleanup_live(&db, &fixtures, corporation, item, deployment, super::runtime::runtime_outcome(result)).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn stranger_cannot_scoop_foreign_deployment() {
    start_content_host().await;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel();
    let result = super::runtime::cold_runtime(move || async move {
        let (mut owner, type_id) = open(None).await;
        let (account, owner_id) = (owner.account, owner.owner);
        keys_tx.send((account, owner_id, 0, 0, 0)).unwrap();
        let item = native_drop(&mut owner, type_id, None).await;
        let deployment = stored(&owner.db, item).await.deployment_id;
        keys_tx.send((account, owner_id, item, deployment, 0)).unwrap();
        let mut stranger = Fixture::real_system().await;
        keys_tx.send((stranger.account, stranger.owner, 0, 0, 0)).unwrap();
        stranger.relocate_legal().await;
        assert_eq!(owner.system, stranger.system, "both fixtures relocated into the legal system");
        let cfg = std::sync::Arc::new(infinity_config::Config::default());
        let login = crate::handshake::Login { user_id: stranger.account, user_name: "stranger".into(), role: 0, client_id: stranger.owner, session_id: stranger.owner, language_id: "EN".into() };
        let (_listener, _peer, mut stranger_client) = crate::services::tests::connected_client(owner.db.clone(), owner.sde.clone(), owner.world.clone(), cfg, login).await;
        stranger_client.session.apply(vec![
            ("charid", Value::Int(stranger.owner)),
            ("shipid", Value::Int(stranger.ship)),
            ("corpid", Value::Int(1)),
            ("solarsystemid", Value::Int(owner.system)),
            ("solarsystemid2", Value::Int(owner.system)),
        ]);
        // The source refuses before any actor reservation: no shared ball is needed.
        assert!(native_scoop(&mut stranger_client, owner.system, item).await.is_err());
        let retained = load_items(&owner.db, ItemQuery::Id(item)).await.unwrap().pop().expect("retained root");
        assert_eq!((retained.location_id, retained.owner_id, retained.flag_id), (owner.system, owner.owner, 0));
        assert!(terminal_receipt(&owner.db, deployment).await.is_none());
        assert_eq!(receipt_count(&owner.db, deployment).await, 0);
    }).await;
    let (fixtures, item, deployment, corporation) = collect_keys(&keys_rx);
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    cleanup_live(&db, &fixtures, corporation, item, deployment, super::runtime::runtime_outcome(result)).await;
}

async fn activate(fixture: &mut Fixture, item: i64, effect: &str) {
    let kwargs = Value::None;
    let params = Value::tuple([Value::Int(fixture.system), Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
    let args = [Value::Int(item), Value::str(effect), Value::None, Value::Int(0)];
    let call = Call { request: None, service: "dogmaIM", method: "Activate", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
    crate::services::dogma::dispatch(&mut fixture.client, &call).await.unwrap();
}

async fn wait_delay(anchor_delay_ms: i64) {
    tokio::time::sleep(std::time::Duration::from_millis(u64::try_from(anchor_delay_ms).unwrap_or(0) + 50)).await;
}


/// Run the one unacknowledged phase deadline and acknowledge it like the
/// scheduler runner, so the next manual phase owns the only remaining deadline.
async fn run_phase(fixture: &Fixture, deployment: i64) {
    let prefix = format!("deployable-lifecycle/{deployment}/");
    let rows = fixture.db.query("SELECT job_id, kind, due_at, payload FROM game.jobs WHERE starts_with(job_id, $1)", &[&prefix]).await.unwrap();
    assert_eq!(rows.len(), 1, "one unacknowledged phase deadline for deployment {deployment}");
    let row = rows.into_iter().next().unwrap();
    let id: String = row.get("job_id");
    jobs::handle_lifecycle(fixture.db.clone(), fixture.world.clone(), infinity_storage::jobs::Job {
        id: id.clone(), kind: row.get("kind"), due_at: row.get("due_at"), payload: row.get("payload"),
    }).await.unwrap();
    fixture.db.execute("DELETE FROM game.jobs WHERE job_id=$1", &[&id]).await.unwrap();
}

/// Install a second fixture's allocated hull and condition into the owning
/// actor, because separate fixtures have separate Worlds.
async fn join_owner_world(owner: &Fixture, member: &Fixture) {
    assert_eq!(owner.system, member.system, "both fixtures relocated into the legal system");
    let ship = member.ship;
    let ball = member.world.remove_ball(member.system, ship).await.expect("member hull");
    owner.world.add_ship(owner.system, ball).await.unwrap();
    let fit = crate::services::fit::Fit::load(&owner.db, owner.sde.clone(), member.owner, ship).await.unwrap();
    let condition = crate::services::combat::prepare_condition_with_fit(&owner.db, ship, &fit.dogma).await.unwrap();
    owner.world.with(owner.system, move |s| s.install_condition(ship, condition.into_condition(), fit)).await.unwrap();
}

async fn stored(db: &crate::db::Db, item: i64) -> space_items::SpaceItem {
    space_items::get(db, item).await.unwrap().expect("space-item lifecycle")
}

async fn terminal_receipt(db: &crate::db::Db, deployment: i64) -> Option<space_items::TerminalReceipt> {
    space_items::receipt(db, deployment).await.unwrap()
}

async fn receipt_count(db: &crate::db::Db, deployment: i64) -> i64 {
    db.query_one("SELECT count(*)::bigint AS count FROM game.deployable_terminal_receipts WHERE deployment_id=$1", &[&deployment]).await.unwrap().get("count")
}

/// Collect the fixture scalars and the deployment identity sent by the scenario.
fn collect_keys(rx: &std::sync::mpsc::Receiver<Keys>) -> (Vec<(i64, i64)>, i64, i64, i64) {
    let mut fixtures = Vec::new();
    let (mut item, mut deployment, mut corporation) = (0_i64, 0_i64, 0_i64);
    for (account, character, i, d, c) in rx.try_iter() {
        if !fixtures.contains(&(account, character)) { fixtures.push((account, character)); }
        if i != 0 { item = i; }
        if d != 0 { deployment = d; }
        if c != 0 { corporation = c; }
    }
    if fixtures.is_empty() { fixtures.push((0, 0)); }
    (fixtures, item, deployment, corporation)
}

/// Delete the owned rows only after the scenario runtime and its Worlds ended.
async fn cleanup_live(db: &crate::db::Db, fixtures: &[(i64, i64)], corporation: i64, item: i64, deployment: i64, outcome: std::thread::Result<()>) {
    if corporation > 0 {
        let members: Vec<i64> = fixtures.iter().map(|(_, character)| *character).collect();
        crate::services::tests::fixture::cleanup_corporation(db, corporation, &members, 0).await.unwrap();
    }
    for &(account, character) in fixtures.iter().skip(1) {
        let scalar = crate::services::tests::fixture::Fixture { account, character };
        super::runtime::cleanup_cold(db, scalar, None, Ok(())).await;
    }
    let (account, character) = fixtures[0];
    let scalar = crate::services::tests::fixture::Fixture { account, character };
    let mobile = (item > 0 && deployment > 0).then_some((item, Some((deployment, 0_i64))));
    super::runtime::cleanup_cold(db, scalar, mobile, outcome).await;
}
