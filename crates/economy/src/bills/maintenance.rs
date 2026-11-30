//! Guarded office bill issuance and expired-lease settlement within one transaction.
//! Scan scheduling, live station guests and authored alliance governance stay runtime-owned.
use super::settlement::OfficeNotifications;
use infinity_service::{call::{db_err, notify_error, CallError}, outbox::Notifications};
use infinity_storage::{Executor, dao::{bills as bills_dao, offices}};
use infinity_core::{consts::{FILETIME_DAY, RENTAL_DAYS}, isk::IskAmount, time::filetime_now, messages};
use infinity_sde::Sde;
use marshal::Value;
use std::future::Future;

pub trait BillingRuntime<O>: OfficeNotifications<O> {
    fn rent_price(sde: &Sde, station: i64) -> f64;
    fn expire_current(ex: &(impl Executor + ?Sized), due: &bills_dao::DueLease) -> impl Future<Output = Result<offices::LeaseState, CallError>> + Send;
    fn corp_asset_notice(outbox: &mut O, station: i64, items: Vec<Value>, audience: &[i64]);
}

pub fn renewal_quote<R: BillingRuntime<O>, O>(sde: &Sde, due: &bills_dao::DueLease) -> Result<(i64, IskAmount), CallError> {
    // A station without its mapped genuine landlord cannot issue a renewal debt.
    let landlord = sde.map.station(due.station_id).and_then(|station| station.owner_id)
        .ok_or_else(|| notify_error(messages::offices::OFFICE_STATION_UNSUPPORTED))?;
    let amount = IskAmount::from_isk(R::rent_price(sde, due.station_id)).map_err(db_err)?;
    Ok((landlord, amount))
}
pub async fn issue_renewal_in<R: OfficeNotifications<O>, O: Notifications>(tx: &(impl Executor + ?Sized), outbox: &mut O, due: &bills_dao::DueLease, landlord: i64, amount: IskAmount) -> Result<(), CallError> {
    if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[due.corporation_id], &[]).await.map_err(db_err)?
        || !infinity_storage::dao::items::ship::lock_reload_ship(tx, due.office_id).await.map_err(db_err)? {
        return Err(notify_error(messages::offices::OFFICE_NOT_RENTED));
    }
    let now = filetime_now();
    let end = due.rented_until.checked_add(RENTAL_DAYS * FILETIME_DAY)
        .ok_or_else(|| notify_error(messages::offices::OFFICE_NOT_RENTED))?;
    // The lease must still be Active with exactly this boundary; a
    // re-rented or unrented office cannot receive its stale bill.
    let Some(lease) = offices::get(tx, due.office_id).await.map_err(db_err)? else {
        return Err(notify_error(messages::offices::OFFICE_NOT_RENTED));
    };
    if !lease.is_active(now) || lease.rented_until != due.rented_until || lease.corporation_id != due.corporation_id || lease.station_id != due.station_id {
        return Err(notify_error(messages::offices::OFFICE_NOT_RENTED));
    }
    if !bills_dao::issue_renewal(tx, due.corporation_id, landlord, &amount, due.rented_until, due.office_id, due.station_id,
        due.rented_until, end, now).await.map_err(db_err)? {
        return Err(notify_error(messages::offices::OFFICE_NOT_RENTED));
    }
    for id in R::management_members(tx, due.corporation_id).await? {
        outbox.notify_pilot(id, "OnBillReceived", vec![]);
    }
    Ok(())
}
pub async fn expire_in<R: BillingRuntime<O>, O: Notifications>(tx: &(impl Executor + ?Sized), outbox: &mut O, sde: &Sde, lease: &bills_dao::DueLease, guests: &[i64]) -> Result<(), CallError> {
    let (corp, station, office) = (lease.corporation_id, lease.station_id, lease.office_id);
    if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[corp], &[]).await.map_err(db_err)? {
        return Err(notify_error(messages::offices::OFFICE_NOT_RENTED));
    }
    R::expire_current(tx, &lease).await?;
    let members = infinity_storage::dao::characters::members::active_ids(tx, corp).await.map_err(db_err)?;
    R::office_rental_notice(outbox, corp, office, &members, &guests);
    let items = infinity_service::items::load_items(tx, &sde, infinity_storage::dao::items::loading::ItemQuery::Location(office)).await.map_err(db_err)?;
    let audience = R::management_members(tx, corp).await?;
    R::corp_asset_notice(outbox, station, items.iter().map(|item| infinity_service::items::item_row(&item)).collect(), &audience);
    Ok(())
}
