//! Proved destination refusal with a lost abort result still resolves the exact
//! original operation: it commits the abort cut, hands the same claim back, and
//! returns the original business refusal. Restoring eligibility never re-Scoops,
//! and the real scheduler runner disposes the original job without a move.
use super::*;

pub(super) async fn prepared_destination_scenario(mut fixture: Fixture, type_id: i32, mobile_tx: MobileSender) {
    let item = native_drop(&mut fixture, type_id, Some(&mobile_tx)).await;
    let before = state(&fixture.db, item).await;
    mobile_tx.send((item, Some((before.deployment_id, before.revision + 1)))).unwrap();
    let (deployment, operation, system) = (before.deployment_id, before.revision + 1, fixture.system);
    let (db, world) = (fixture.db.clone(), Arc::clone(&fixture.world));
    let original_moves = moves(&db, item).await;
    let (controlled, control) = fixture.client.db.with_commit_result_control();
    fixture.client.db = controlled;
    let (shutdown, receiver) = tokio::sync::watch::channel(false);
    let outcome = crate::tests::catch_scenario(async {
        let rpc = native_scoop(&mut fixture.client, system, item);
        tokio::pin!(rpc);
        let mut classed = arm_commit(&control);
        await_commit(&mut classed, rpc.as_mut(), "classification").await;
        let admitted = claim(&world, system, item, deployment, operation).await.expect("admitted claim");
        let captured_health = (admitted.capture.shield, admitted.capture.armor_damage, admitted.capture.hull_damage, admitted.capture.sampled_at);
        let mut prepared = arm_commit(&control);
        classed.deliver().await.unwrap();
        await_commit(&mut prepared, rpc.as_mut(), "prepare").await;
        let prepared_row = state(&db, item).await;
        assert_eq!((prepared_row.revision, prepared_row.pending_terminal.is_some()), (operation, true));
        let prepared_epoch = prepared_row.terminal_epoch;
        let stored = job_payload(&db, deployment, operation).await;
        // Move the pilot away so the real destination check refuses the move.
        db.execute("UPDATE game.characters SET solar_system_id=$2 WHERE character_id=$1", &[&fixture.owner, &(system + 1)]).await.unwrap();
        let mut abort = arm_commit(&control);
        prepared.deliver().await.unwrap();
        await_commit(&mut abort, rpc.as_mut(), "abort commit").await;
        let cut = observed(&db, item, deployment).await;
        assert!(!cut.pending && cut.epoch == prepared_epoch + 1 && !cut.receipt,
            "abort cut: pending={}, epoch={}, receipt={}, prepared_epoch={}", cut.pending, cut.epoch, cut.receipt, prepared_epoch);
        // Lose the abort result: the commit stands, the caller sees an error.
        abort.lose_result().await.unwrap();
        let error = rpc.await.expect_err("destination refusal must not be success");
        match error {
            CallError::User { msg, dict } => {
                assert_eq!(msg, infinity_core::messages::MSG_CUSTOM_NOTIFY);
                assert_eq!(dict.len(), 1);
                assert_eq!(dict[0].0, "notify");
                match &dict[0].1 {
                    Value::Unicode(text) => assert_eq!(text.as_str(), infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION),
                    _ => panic!("the refusal dictionary changed shape"),
                }
            }
            other => panic!("expected the original refusal, got {other:?}"),
        }
        // The same claim is handed back and nothing moved.
        assert!(claim(&world, system, item, deployment, operation).await.is_none());
        assert_eq!(row(&db, item).await, (system, 0, fixture.owner, true, 1));
        assert_eq!(health(&db, item).await, captured_health);
        assert_eq!((receipts(&db, deployment).await, moves(&db, item).await), (0, original_moves));
        assert_eq!(job_payload(&db, deployment, operation).await, stored);
        // Restoring eligibility is not permission to run the old Scoop.
        db.execute("UPDATE game.characters SET solar_system_id=$2 WHERE character_id=$1", &[&fixture.owner, &system]).await.unwrap();
        assert!(claim(&world, system, item, deployment, operation).await.is_none());
        // The real runner disposes the original job by the positive abort cut.
        let runner = crate::scheduler::runner::start(db.clone(), Arc::clone(&world), crate::services::scheduler_registrations(), infinity_config::scheduler::SchedulerConfig { poll_secs: 1, ..Default::default() }, receiver).unwrap();
        crate::scheduler::wake();
        bounded("runner ack", async { while db.query_opt("SELECT 1 FROM game.jobs WHERE job_id=$1", &[&jobs::id(deployment, operation)]).await.unwrap().is_some() { tokio::task::yield_now().await; } }).await;
        let _ = shutdown.send(true);
        bounded("runner join", runner).await.unwrap();
        assert_eq!(row(&db, item).await, (system, 0, fixture.owner, true, 1));
        assert_eq!((receipts(&db, deployment).await, moves(&db, item).await), (0, original_moves));
    }).await;
    if let Err(panic) = outcome { let _ = shutdown.send(true); std::panic::resume_unwind(panic); }
}
