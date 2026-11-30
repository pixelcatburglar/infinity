//! Runtime turnover and exact fixture cleanup for deployable service proofs.
use super::{space_items, LockRequest, LockStrength}; use infinity_service::call::CallError;
use std::future::Future;
pub(super) type MobileSender = std::sync::mpsc::Sender<(i64, Option<(i64, i64)>)>;

/// Drop the owning runtime before returning its result, including a held commit gate.
pub(super) async fn cold_runtime<F, Fut, T>(work: F) -> Result<T, tokio::task::JoinError>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = T> + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let result = runtime.block_on(work());
        drop(runtime);
        result
    }).await
}

pub(super) async fn owned_case<F, Fut>(scenario: F)
where
    F: FnOnce(super::Fixture, i32, MobileSender) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + 'static,
{
    let (fixture_tx, fixture_rx) = std::sync::mpsc::channel();
    let (mobile_tx, mobile_rx) = std::sync::mpsc::channel();
    let result = cold_runtime(move || async move {
        let (fixture, type_id) = super::open(Some(fixture_tx)).await;
        scenario(fixture, type_id, mobile_tx).await;
    }).await;
    finish_owned(fixture_rx, mobile_rx, result).await;
}


/// Convert an owning runtime's join result into the panic result cleanup expects.
pub(super) fn runtime_outcome(result: Result<(), tokio::task::JoinError>) -> std::thread::Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.is_panic() => Err(error.into_panic()),
        Err(error) => Err(Box::new(format!("owner runtime failed: {error}")) as Box<dyn std::any::Any + Send>),
    }
}

pub(super) async fn finish_owned(
    fixture_rx: std::sync::mpsc::Receiver<(i64, i64, i64)>,
    mobile_rx: std::sync::mpsc::Receiver<(i64, Option<(i64, i64)>)>,
    result: Result<(), tokio::task::JoinError>,
) {
    let mut outcome = runtime_outcome(result);
    let mut fixtures = Vec::new();
    for keys in fixture_rx { if !fixtures.contains(&keys) { fixtures.push(keys); } }
    let mobile = mobile_rx.into_iter().last();
    let cleanup = crate::tests::catch_scenario(async {
        let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let last = fixtures.last().copied();
        for (account, character, ship) in fixtures {
            let scalar = crate::services::tests::fixture::Fixture { account, character };
            let selected = if Some((account, character, ship)) == last { mobile } else { None };
            let result = crate::tests::catch_scenario(async {
                db.transaction(|tx, _: &mut ()| Box::pin(async move {
                    crate::services::ship::deployables::terminal::read_committed(tx).await?;
                    crate::services::drones::tests::fixture::allocation_fence(tx, account).await.map_err(infinity_service::call::db_err)?;
                    Ok::<(), CallError>(())
                }), |(), ()| async move { Ok(()) }).await.unwrap();
                cleanup_cold(&db, scalar, selected, Ok(())).await;
            }).await;
            if let Err(error) = result {
                if outcome.is_ok() { outcome = Err(error); }
                else { tracing::error!(target: "infinity_server::services::ship::deployables::tests::runtime", "additional fixture cleanup failed after an earlier panic"); }
            }
        }
    }).await;
    if let Err(error) = cleanup {
        if outcome.is_ok() { outcome = Err(error); }
        else { tracing::error!(target: "infinity_server::services::ship::deployables::tests::runtime", "fixture cleanup setup failed after an earlier panic"); }
    }
    if let Err(error) = outcome { std::panic::resume_unwind(error); }
}

pub(super) async fn cleanup_cold(db: &crate::db::Db, scalar: crate::services::tests::fixture::Fixture, mobile: Option<(i64, Option<(i64, i64)>)>, outcome: std::thread::Result<()>) {
    let cleanup = crate::tests::catch_scenario(async {
        let extra = mobile.map(|(item, _)| vec![item]).unwrap_or_default();
        let captured = crate::services::tests::fixture::capture_fixture_rows(db, &[scalar], &extra).await.unwrap();
        if let Some((item, terminal)) = mobile {
            let sde = crate::tests::shared_sde(db).await;
            let deployment = terminal.map(|(deployment, _)| deployment);
            db.transaction(|tx, _: &mut ()| {
                let (sde, deployment) = (sde.clone(), deployment);
                Box::pin(async move {
                    crate::services::ship::deployables::terminal::read_committed(tx).await?;
                    let owned = tx.query("SELECT item_id, deployment_id FROM game.space_item_state WHERE item_id IN (SELECT item_id FROM game.items WHERE owner_id=$1) ORDER BY item_id", &[&scalar.character]).await.map_err(infinity_service::call::db_err)?;
                    let mut roots: Vec<i64> = owned.iter().map(|row| row.get("item_id")).collect();
                    roots.push(item);
                    roots.sort_unstable();
                    roots.dedup();
                    let requests: Vec<_> = roots.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
                    let _roots = infinity_service::items::custody::lock_items(tx, &sde, &requests, &roots).await?;
                    for &root in &roots { let _ = space_items::lock(tx, root).await.map_err(infinity_service::call::db_err)?; }
                    let mut deployments: Vec<i64> = owned.iter().map(|row| row.get("deployment_id")).collect();
                    let receipts = tx.query("SELECT deployment_id FROM game.deployable_terminal_receipts WHERE source_owner_id=$1", &[&scalar.character]).await.map_err(infinity_service::call::db_err)?;
                    deployments.extend(receipts.iter().map(|row| row.get::<_, i64>("deployment_id")));
                    deployments.extend(deployment);
                    deployments.sort_unstable();
                    deployments.dedup();
                    for deployment in deployments {
                        for prefix in [
                            format!("deployable-terminal/{deployment}/"),
                            format!("deployable-lifecycle/{deployment}/"),
                            format!("deployable-lifecycle/expiry/{deployment}/"),
                        ] {
                            tx.execute("DELETE FROM game.jobs WHERE starts_with(job_id, $1)", &[&prefix]).await.map_err(infinity_service::call::db_err)?;
                        }
                        tx.execute("DELETE FROM game.deployable_terminal_receipts WHERE deployment_id=$1 AND (source_owner_id=$2 OR item_id=$3)", &[&deployment, &scalar.character, &item]).await.map_err(infinity_service::call::db_err)?;
                    }
                    tx.execute("DELETE FROM game.progress_events WHERE kind='ItemsMoved' AND (payload->'ItemsMoved'->>'item_id')::bigint=$1", &[&item]).await.map_err(infinity_service::call::db_err)?;
                    tx.execute("DELETE FROM game.space_item_state WHERE item_id=ANY($1) AND item_id IN (SELECT item_id FROM game.items WHERE owner_id=$2)", &[&roots, &scalar.character]).await.map_err(infinity_service::call::db_err)?;
                    Ok::<(), CallError>(())
                })
            }, |(), ()| async move { Ok(()) }).await.unwrap();
        }
        crate::services::tests::fixture::cleanup(db, scalar).await.unwrap();
        crate::services::tests::fixture::assert_fixture_removed(db, &captured).await.unwrap();
    }).await;
    match (outcome, cleanup) {
        (Err(original), Err(cleanup)) => {
            let detail = cleanup.downcast_ref::<String>().map(String::as_str).or_else(|| cleanup.downcast_ref::<&str>().copied()).unwrap_or("non-string panic");
            tracing::error!(target: "infinity_server::services::ship::deployables::tests::runtime", cleanup = %detail, "fixture cleanup failed after scenario panic");
            std::panic::resume_unwind(original);
        }
        (Err(original), Ok(())) => std::panic::resume_unwind(original),
        (Ok(()), Err(cleanup)) => std::panic::resume_unwind(cleanup),
        (Ok(()), Ok(())) => {}
    }
}
