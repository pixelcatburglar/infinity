//! The periodic billing scan (scheduler `BILLS`) first reconciles alliance
//! periods and closes overdue alliances, before any automatic payment. It then
//! issues office renewals, attempts still-live debts and expires leases. Each
//! row settles in its own market-locked transaction; internal errors propagate
//! to the scheduler retry while ordinary business refusals (insufficient funds,
//! a lease that moved on) skip to the next row. No grace period: at the boundary
//! an unpaid term simply expires.

use super::settlement;
use infinity_economy::bills::settlement::Payer;
use infinity_core::time::filetime_now;
use infinity_storage::dao::bills as bills_dao;
use crate::db::{outbox::dispatch_world, Db};
use infinity_service::call::{db_err, CallError};
use infinity_economy::market;
use crate::space::World;
use infinity_core::consts::FILETIME_DAY;
use std::future::Future;
use std::sync::Arc;
use tracing::info;

/// Issue the renewal bill for one due lease, guarded so a rerun or a concurrent
/// rent change cannot produce a duplicate period row.
async fn issue_renewal(db: &Db, world: &World, due: &bills_dao::DueLease) -> Result<(), CallError> {
    let (landlord, amount) = infinity_economy::bills::maintenance::renewal_quote::<super::settlement::Runtime, crate::db::outbox::Outbox>(world.sde(), due)?;
    let _trading = market::lock().await;
    db.transaction(
        |tx, outbox: &mut crate::db::outbox::Outbox| {
            let due = (*due).clone();
            Box::pin(async move {
            infinity_economy::bills::maintenance::issue_renewal_in::<super::settlement::Runtime, _>(tx, outbox, &due, landlord, amount).await
        })},
        |value, outbox| async move { dispatch_world(value, outbox, world) },
    ).await?;
    info!(target: "infinity_server::services::bills::maintenance", "bills: billed {} {:.0} ISK rent for office {}", due.corporation_id, amount.wire_isk(), due.office_id);
    Ok(())
}

/// One scan: issue → automatic payment → expiry. Each row settles in its own
/// lock and transaction: a business refusal skips that row, while an internal
/// error ends this scan and the scheduler retries it.
async fn run(db: &Db, world: &World) -> Result<(), CallError> {
    run_at(db, world, filetime_now()).await
}

/// The scheduler's business scan with an explicit clock for real deadline scenarios.
pub(crate) async fn run_at(db: &Db, world: &World, now: i64) -> Result<(), CallError> {
    static RUN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _run = RUN_LOCK.lock().await;
    crate::services::alliances::billing::scan_at(db, world, now).await?;
    let ahead = infinity_config::game().corporations.advance_billing_days.saturating_mul(FILETIME_DAY);
    let due = bills_dao::leases_due(db, now, ahead).await.map_err(db_err)?;
    for lease in due {
        match issue_renewal(db, world, &lease).await {
            Ok(()) => {}
            // A lease that ended or moved on between the scan and the write is
            // skipped; internal errors propagate to the scheduler retry.
            Err(CallError::User { .. }) => continue,
            Err(e) => return Err(e),
        }
    }
    let auto = bills_dao::automatic(db).await.map_err(db_err)?;
    for row in auto {
        // The scan carries the bill, debtor and its observed owner kind; the
        // settlement re-reads the bill, owner, division and executor live.
        let owner = if row.corporation {
            bills_dao::BillOwner::Corporation(row.debtor_id)
        } else {
            bills_dao::BillOwner::Alliance(row.debtor_id)
        };
        match settlement::pay(db, world, row.bill_id, Payer::Automatic { owner }).await {
            Ok(()) => {}
            Err(CallError::Internal(e)) => return Err(db_err(e)),
            Err(CallError::User { .. }) => {
                // A business refusal (insufficient balance, stale bill, changed
                // settings) leaves the bill unpaid for the next scan or expiry.
            }
        }
    }
    let expired = bills_dao::leases_expired(db, now).await.map_err(db_err)?;
    for lease in expired {
        let _trading = market::lock().await;
        let station = lease.station_id;
        let office = lease.office_id;
        let sde = world.sde().clone();
        let guests = world.station_guests(station).iter().map(|session| session.character_id).collect::<Vec<_>>();
        match db.transaction(
            |tx, outbox: &mut crate::db::outbox::Outbox| {
                let guests = guests.clone();
                let lease = lease.clone();
                let sde = sde.clone();
                Box::pin(async move {
                infinity_economy::bills::maintenance::expire_in::<super::settlement::Runtime, _>(tx, outbox, &sde, &lease, &guests).await
            })},
            |value, outbox| async move { dispatch_world(value, outbox, world) },
        ).await {
            Ok(()) => info!(target: "infinity_server::services::bills::maintenance", "bills: office {office} at {station} expired"),
            // The lease moved on (renewed, re-rented or unrented): a stale due row
            // is skipped, not a retryable fault. Internal errors propagate.
            Err(CallError::User { .. }) => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub(crate) fn run_billing(db: Db, world: Arc<World>, _: infinity_storage::jobs::Job) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        match run(&db, &world).await {
            Ok(()) | Err(CallError::User { .. }) => Ok(()),
            Err(CallError::Internal(e)) => Err(e),
        }
    })
}
