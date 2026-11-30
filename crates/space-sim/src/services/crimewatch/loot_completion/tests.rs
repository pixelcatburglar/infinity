//! Pending loot consequence lifecycle: the slot installs, binds its exact
//! event only while executing, seals into an unwritable receipt, clears by
//! identity, and a sealed Unknown is proved once against the same source:
//! commit publishes the original deadline, rollback clears cleanly, a
//! contradiction stays sealed busy.

use infinity_core::time::{filetime_now};
use super::*;

const PENDING_CHAR: i64 = 9_999_000_001;

fn obligation(item: i64, deadline: i64) -> Arc<PendingLootConsequence> {
    Arc::new(PendingLootConsequence::new(PENDING_CHAR, item, deadline))
}

fn moved_event(item: i64) -> GameEvent {
    GameEvent::ItemsMoved { char_id: PENDING_CHAR, item_id: item, from_location_id: 7, to_location_id: 8, quantity: 3 }
}

#[test]
fn slot_rebinds_while_executing_and_seals() {
    let pending = obligation(55, 123);
    install(PENDING_CHAR, pending.clone());
    assert!(slot(PENDING_CHAR).is_some());
    assert!(pending.expected_event().is_none());
    // While the owner is Executing a demonstrably rolled-back retry rebinds
    // the exact attempt fact: the last bind stands.
    pending.expect(moved_event(55));
    pending.expect(moved_event(66));
    assert!(matches!(pending.expected_event(), Some(GameEvent::ItemsMoved { item_id: 66, .. })));
    pending.seal();
    // A sealed receipt is never overwritten.
    pending.expect(moved_event(77));
    assert!(matches!(pending.expected_event(), Some(GameEvent::ItemsMoved { item_id: 66, .. })));
    clear(PENDING_CHAR, &pending);
    assert!(slot(PENDING_CHAR).is_none());
    // A different obligation is never cleared by the old one.
    let other = obligation(56, 123);
    install(PENDING_CHAR, other.clone());
    clear(PENDING_CHAR, &pending);
    assert!(slot(PENDING_CHAR).is_some());
    clear(PENDING_CHAR, &other);
    assert!(slot(PENDING_CHAR).is_none());
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL"]
async fn sealed_unknown_proves_commit_rollback_and_collision() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = std::sync::Arc::new(crate::sde::load(&db).await.unwrap());
    let world = crate::space::World::new(db.clone(), sde, 1);
    let deadline = filetime_now() + 10_000_000 * 60;
    let mut keys: Vec<String> = Vec::new();
    let mut cleanup = Vec::new();
    let scenario = crate::tests::catch_scenario(async {
    // A committed attempt: journal the exact expected event under its fence,
    // then prove the sealed slot settles Committed with its deadline kept.
    let pending = obligation(61, deadline);
    keys.push(pending.key());
    pending.expect(moved_event(61));
    install(PENDING_CHAR, pending.clone());
    pending.seal();
    let key = pending.key();
    let pending_src = pending.clone();
    let event = moved_event(61);
    db.transaction(move |tx, outbox: &mut Outbox| {
        let key = key.clone();
        let event = event.clone();
        let pending = pending_src.clone();
        Box::pin(async move {
            crate::dao::progress::fence_source(tx, &key).await.map_err(infinity_service::call::db_err)?;
            outbox.event_from(pending.source_key(), event);
            Ok::<(), CallError>(())
        })
    }, |_, _| async move { Ok::<(), CallError>(()) }).await.unwrap();
    reconcile_pending_loot(&db, &world, PENDING_CHAR).await.unwrap();
    assert!(slot(PENDING_CHAR).is_none(), "proven commit clears the slot");
    assert!(state().pilots.get(&PENDING_CHAR).map(|p| p.suspect_until).unwrap_or(0) == deadline,
        "a proven commit publishes the original deadline only");
    // A rolled-back attempt: sealed with no journal row, proof clears clean.
    let pending = obligation(62, deadline);
    keys.push(pending.key());
    install(PENDING_CHAR, pending.clone());
    pending.seal();
    reconcile_pending_loot(&db, &world, PENDING_CHAR).await.unwrap();
    assert!(slot(PENDING_CHAR).is_none(), "proven rollback clears without a flag");
    // A foreign source at the same key stays sealed and busy.
    let pending = obligation(63, deadline);
    keys.push(pending.key());
    pending.expect(moved_event(63));
    install(PENDING_CHAR, pending.clone());
    pending.seal();
    let foreign = GameEvent::ItemsMoved { char_id: PENDING_CHAR, item_id: 999, from_location_id: 7, to_location_id: 8, quantity: 3 };
    let key = pending.key();
    let pending_src = pending.clone();
    db.transaction(move |tx, outbox: &mut Outbox| {
        let key = key.clone();
        let foreign = foreign.clone();
        let pending = pending_src.clone();
        Box::pin(async move {
            crate::dao::progress::fence_source(tx, &key).await.map_err(infinity_service::call::db_err)?;
            outbox.event_from(pending.source_key(), foreign);
            Ok::<(), CallError>(())
        })
    }, |_, _| async move { Ok::<(), CallError>(()) }).await.unwrap();
    // A contradicting same-source row settles nothing: the slot stays busy.
    assert!(reconcile_pending_loot(&db, &world, PENDING_CHAR).await.is_err());
    assert!(pending.unknown());
    clear(PENDING_CHAR, &pending);
    }).await;
    // This case's own journal rows and its character's slot/timer state only.
    cleanup.push(crate::tests::catch_scenario(async {
        db.execute("DELETE FROM game.progress_deliveries WHERE event_id IN (SELECT event_id FROM game.progress_events WHERE source_key = ANY($1))", &[&keys]).await.unwrap();
        db.execute("DELETE FROM game.progress_events WHERE source_key = ANY($1)", &[&keys]).await.unwrap();
    }).await);
    cleanup.push(crate::tests::catch_scenario(async {
        state().pilots.remove(&PENDING_CHAR);
    }).await);
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
    for outcome in cleanup { if let Err(panic) = outcome { std::panic::resume_unwind(panic); } }
}
