//! Alliance maintenance ledger policy over immutable membership billing facts.
//! The upper scan pins authored rules, owns the economic guard and resumes real runtime departures.
use infinity_storage::{dao::{alliances, bills::alliance as dao, corporations::registry}, Executor};
use infinity_service::{outbox::Notifications, call::{CallError, db_err}};
use infinity_core::consts::{BILL_STATUS_PAID, BILL_STATUS_UNPAID};
use std::future::Future;
pub async fn issue(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, alliance: i64, start: i64, rules: &super::policy::Policy, now: i64) -> Result<(), CallError> {
    let baseline = alliances::billing::read(ex, alliance).await.map_err(db_err)?;
    let has_period = dao::latest(ex, alliance).await.map_err(db_err)?.is_some();
    let baseline = match (baseline, has_period) {
        (Some(baseline), true) => baseline,
        (None, false) => alliances::billing::establish(ex, alliance, start).await.map_err(db_err)?,
        _ => return Err(db_err(anyhow::anyhow!("alliance maintenance ledger and membership baseline disagree"))),
    };
    let count = alliances::billing::count_at(ex, alliance, &baseline, start).await.map_err(db_err)?;
    let end = start.checked_add(rules.period_ticks).ok_or_else(|| db_err(anyhow::anyhow!("alliance period overflow")))?;
    let due = end.checked_add(rules.grace_ticks).ok_or_else(|| db_err(anyhow::anyhow!("alliance due date overflow")))?;
    let amount = rules.maintenance_fee.checked_mul(count).ok_or_else(|| db_err(anyhow::anyhow!("alliance maintenance amount overflow")))?;
    if dao::issue(ex, alliance, rules.maintenance_creditor, amount, start, end, due, now).await.map_err(db_err)? {
        for pilot in alliances::pilots(ex, Some(alliance), None).await.map_err(db_err)? {
            outbox.notify_pilot(pilot, "OnBillReceived", vec![]);
        }
    }
    Ok(())
}


pub async fn scan_period(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, alliance: i64, rules: &super::policy::Policy, now: i64) -> Result<bool, CallError> {
                registry::lock_admission(ex, &[alliance], &[], &[]).await.map_err(db_err)?;
                if dao::closing(ex, alliance).await.map_err(db_err)? { return Ok(true); }
                if !alliances::exists(ex, alliance).await.map_err(db_err)? { return Ok(false); }
                match dao::latest(ex, alliance).await.map_err(db_err)? {
                    None => {
                        let start = now.max(infinity_core::time::filetime_now());
                        issue(ex, outbox, alliance, start, &rules, start).await?;
                    }
                    Some(bill) if bill.due <= now && bill.status == BILL_STATUS_UNPAID => {
                        let closing = dao::begin_close(ex, alliance, bill.bill_id, now).await.map_err(db_err)?;
                        if closing { infinity_storage::dao::bills::close_unpaid(ex, bill.bill_id, infinity_core::consts::BILL_STATUS_EXPIRED, now).await.map_err(db_err)?; }
                        return Ok(closing);
                    }
                    Some(bill) if bill.period_end.is_some_and(|end| end <= now) && bill.status == BILL_STATUS_PAID => {
                        issue(ex, outbox, alliance, bill.period_end.unwrap(), &rules, now).await?;
                    }
                    _ => return Ok(false),
                }
                Ok(false)
}

/// Catch up immutable billing periods before any automatic-payment consumer runs.
/// Dispatch is synchronous; maintenance departure is the real asynchronous upper law bridge.
pub async fn scan<C, O, F>(db: &C, rules: &super::policy::Policy, now: i64, dispatch: impl Fn(bool, O) -> Result<bool, CallError> + Copy + Send + Sync, close_overdue: impl Fn(i64) -> F + Send + Sync) -> Result<(), CallError>
where
    C: infinity_storage::transaction::TransactionContext<O>,
    O: Notifications + Default,
    F: Future<Output = Result<(), CallError>> + Send,
{
    let rules = *rules;
    for active in dao::active(db).await.map_err(db_err)? {
        let alliance = active.id;
        loop {
            let _market = infinity_economy::market::lock().await;
            let closing = db.transaction(|tx, outbox: &mut O| Box::pin(async move {
                scan_period(tx, outbox, alliance, &rules, now).await
            }), |value, outbox| std::future::ready(dispatch(value, outbox))).await?;
            drop(_market);
            if closing {
                close_overdue(alliance).await?;
                break;
            }
            // A newly issued historic period must be checked for expiry before
            // automatic payment can see it. A paid sequence can catch up here.
            let Some(latest) = dao::latest(db, alliance).await.map_err(db_err)? else { break };
            if latest.due > now || latest.status != BILL_STATUS_UNPAID { break; }
        }
    }
    Ok(())
}
