//! Final empty-alliance retirement shared by ordinary departure and resumed
//! maintenance closure. Callers hold the economy guard and alliance admission,
//! and have checked that no members remain. Sovereignty owns Hub/policy cleanup;
//! the existing bill ledger owns debt.
use super::*;

pub async fn close_empty(db: &(impl Executor + ?Sized), outbox: &mut impl AllianceEffects, alliance: i64, now: i64) -> Result<(), CallError> {
    outbox.close_empty_alliance(db, alliance).await?;
    let applications = dao::applications(db, dao::ApplicationFilter::Alliance(alliance)).await.map_err(db_err)?;
    dao::close_alliance(db, alliance).await.map_err(db_err)?;
    dao::delete_alliance_applications(db, alliance).await.map_err(db_err)?;
    for application in applications {
        queue_application_changed(db, outbox, alliance, application.corporation, Some(application_line(application))).await?;
    }
    infinity_storage::dao::bills::alliance::cancel(db, alliance, now).await.map_err(db_err)?;
    Ok(())
}

/// Final retry-safe maintenance closure after all real runtime departures completed.
pub async fn close_overdue_empty(ex: &(impl Executor + ?Sized), outbox: &mut impl AllianceEffects, alliance: i64) -> Result<(), CallError> {
        infinity_storage::dao::corporations::registry::lock_admission(ex, &[alliance], &[], &[]).await.map_err(db_err)?;
        if infinity_storage::dao::bills::alliance::closing(ex, alliance).await.map_err(db_err)? {
            if !dao::members(ex, alliance).await.map_err(db_err)?.is_empty() { return Err(notify_error(messages::CORP_NOT_ALLIANCE_MEMBER)); }
            close_empty(ex, outbox, alliance, infinity_core::time::filetime_now()).await?;
        }
        Ok(())
}
