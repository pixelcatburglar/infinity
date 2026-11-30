//! The one exact bill settlement for every payer: a character paying their own
//! debt, an authorized corporation member paying from a chosen division, an
//! alliance's current executor paying from the alliance's configured division,
//! or the scheduler's automatic payment for a configured owner. Authority is
//! re-read inside the transaction; stale scanned or client-supplied settings,
//! executors and divisions never shortcut it. An office rental bill pays only
//! while its covered term is still live and extends the lease exactly from its
//! boundary. Alliance maintenance refuses expired periods or closing alliances;
//! payment settles the fixed ledger amount without extending a separate clock.

use infinity_storage::{Executor, dao::bills as bills_dao};
use crate::db::{outbox::{dispatch_world, Outbox}, Db};
use infinity_service::call::{db_err, CallError};
use infinity_economy::market;
use crate::space::World;
use infinity_economy::bills::settlement::{pay_in, OfficeNotifications, Payer};
use tracing::info;

pub(crate) struct Runtime;
impl<E: Send> OfficeNotifications<Outbox<E>> for Runtime {
    fn management_members(ex: &(impl Executor + ?Sized), corp: i64) -> impl std::future::Future<Output = Result<Vec<i64>, CallError>> + Send {
        crate::services::offices::notifications::management_members(ex, corp)
    }
    fn office_rental_notice(outbox: &mut Outbox<E>, corp: i64, office: i64, members: &[i64], guests: &[i64]) {
        crate::services::offices::notifications::office_rental_notice(outbox, corp, office, members, guests);
    }
}
pub(crate) async fn pay(db: &Db, world: &World, bill: i64, payer: Payer) -> Result<(), CallError> {
    let _trading = market::lock().await;
    let station = bills_dao::get(db, bill).await.map_err(db_err)?.and_then(|row| {
        (row.bill_type == infinity_core::consts::BILL_TYPE_RENTAL).then_some(row.external_id2).flatten()
    });
    let guests = station.map(|station| world.station_guests(station).iter().map(|session| session.character_id).collect::<Vec<_>>()).unwrap_or_default();
    db.transaction(
        |tx, outbox: &mut Outbox| {
            let guests = guests.clone();
            Box::pin(async move { pay_in::<Runtime, _>(tx, outbox, bill, payer, station, &guests).await })
        },
        |(debtor, creditor, amount), outbox| async move {
            dispatch_world((), outbox, world)?;
            info!(target: "infinity_server::services::bills::settlement", "bills: {debtor} paid bill {bill} ({:.0} ISK to {creditor})", amount.wire_isk());
            Ok(())
        },
    ).await?;
    Ok(())
}

impl<E: Send> infinity_economy::bills::maintenance::BillingRuntime<Outbox<E>> for Runtime {
    fn rent_price(sde: &infinity_sde::Sde, station: i64) -> f64 {
        crate::services::offices::rent_price(sde, station)
    }
    fn expire_current(ex: &(impl Executor + ?Sized), due: &bills_dao::DueLease) -> impl std::future::Future<Output = Result<infinity_storage::dao::offices::LeaseState, CallError>> + Send {
        crate::services::offices::lifecycle::expire_current(ex, due)
    }
    fn corp_asset_notice(outbox: &mut Outbox<E>, station: i64, items: Vec<marshal::Value>, audience: &[i64]) {
        crate::services::offices::notifications::corp_asset_notice(outbox, station, items, audience);
    }
}
