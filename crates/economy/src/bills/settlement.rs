//! The one exact bill settlement for every payer: a character paying their own
//! debt, an authorized corporation member paying from a chosen division, an
//! alliance's current executor paying from the alliance's configured division,
//! or the scheduler's automatic payment for a configured owner. Authority is
//! re-read inside the transaction; stale scanned or client-supplied settings,
//! executors and divisions never shortcut it. An office rental bill pays only
//! while its covered term is still live and extends the lease exactly from its
//! boundary. Alliance maintenance refuses expired periods or closing alliances;
//! payment settles the fixed ledger amount without extending a separate clock.

use infinity_storage::{Executor, dao::{bills as bills_dao, corporations::registry, offices}};
use infinity_core::{consts::{BILL_TYPE_RENTAL as BILL_RENTAL, SETTLED_BILL_TYPES, ACCOUNT_CASH, ROLE_ACCOUNTANT}, time::filetime_now, isk::IskAmount, messages};
use infinity_service::{call::{db_err, notify_error, CallError}, outbox::Notifications, corporation};
use crate::{corpwallet, wallets::{self, WalletEvents}};
use std::future::Future;

pub trait OfficeNotifications<O>: Sync {
    fn management_members(ex: &(impl Executor + ?Sized), corp: i64) -> impl Future<Output = Result<Vec<i64>, CallError>> + Send;
    fn office_rental_notice(outbox: &mut O, corp: i64, office: i64, members: &[i64], guests: &[i64]);
}

/// Who settles a bill; the scheduler may only ever construct `Automatic`.
#[derive(Clone, Copy)]
pub enum Payer {
    /// The debtor character paying their own bill.
    Character { actor: i64 },
    /// An authorized member paying from `corporation`'s division `key`.
    Corporation { actor: i64, corporation: i64, key: i32 },
    /// The alliance's current executor paying from the client's selected key on
    /// the executor wallet.
    Alliance { actor: i64, alliance: i64, executor: i64, key: i32 },
    /// The billing scan paying from the owner's configured division.
    Automatic { owner: bills_dao::BillOwner },
}

/// What a payment resolves to inside the transaction.
struct Settlement {
    /// Wallet entity actually debited (`None` for the character's own wallet).
    debtor_corp: Option<i64>,
    /// Division for a corporate debit.
    key: i32,
    /// Organizations locked for authority: (alliances, corps, characters).
    locks: (Vec<i64>, Vec<i64>, Vec<i64>),
}

/// Verify the payer against the current bill inside the transaction and map it
/// to the wallet debit; a refusal rolls everything back.
async fn admit(ex: &(impl infinity_storage::Executor + ?Sized), bill: &bills_dao::Bill, payer: &Payer, expected_debtor: i64) -> Result<Settlement, CallError> {
    if bill.debtor_id != expected_debtor {
        return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
    }
    match *payer {
        Payer::Character { actor } => {
            if bill.debtor_id != actor {
                return Err(notify_error(messages::BILL_NOT_OWNED_BY_CHARACTER));
            }
            Ok(Settlement { debtor_corp: None, key: 0,
                locks: (vec![], vec![], vec![actor]) })
        }
        Payer::Corporation { actor, corporation, key } => {
            if bill.debtor_id != corporation {
                return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
            }
            Ok(Settlement { debtor_corp: Some(corporation), key,
                locks: (vec![], vec![corporation], vec![actor]) })
        }
        Payer::Alliance { actor, alliance, executor, key } => {
            if bill.debtor_id != alliance {
                return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
            }
            Ok(Settlement { debtor_corp: Some(executor), key,
                locks: (vec![alliance], vec![executor], vec![actor]) })
        }
        Payer::Automatic { owner } => {
            if bill.debtor_id != owner.id() {
                return Err(notify_error(messages::BILL_ALREADY_PAID_OR_MISSING));
            }
            match owner {
                bills_dao::BillOwner::Corporation(corp) => {
                    let key = bills_dao::division(ex, owner).await.map_err(db_err)?
                        .ok_or_else(|| notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED))?;
                    Ok(Settlement { debtor_corp: Some(corp), key,
                        locks: (vec![], vec![corp], vec![]) })
                }
                bills_dao::BillOwner::Alliance(alliance) => {
                    let key = bills_dao::division(ex, owner).await.map_err(db_err)?
                        .ok_or_else(|| notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED))?;
                    let Some(executor) = infinity_storage::dao::alliances::executor_corp(ex, alliance).await.map_err(db_err)? else {
                        return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
                    };
                    Ok(Settlement { debtor_corp: Some(executor), key,
                        locks: (vec![alliance], vec![executor], vec![]) })
                }
            }
        }
    }
}

/// Guarded bill settlement within the caller's one managed transaction.
pub async fn pay_in<R, O>(
    tx: &(impl Executor + ?Sized), outbox: &mut O, bill: i64, payer: Payer,
    station: Option<i64>, guests: &[i64],
) -> Result<(i64, i64, IskAmount), CallError>
where O: Notifications + WalletEvents, R: OfficeNotifications<O>,
{
    let Some(r) = bills_dao::get(tx, bill).await.map_err(db_err)? else {
        return Err(notify_error(messages::BILL_ALREADY_PAID_OR_MISSING));
    };
    if r.status != infinity_core::consts::BILL_STATUS_UNPAID {
        return Err(notify_error(messages::BILL_ALREADY_PAID_OR_MISSING));
    }
    // Pre-read identifiers only to choose the sorted lock set.
    let settlement = admit(tx, &r, &payer, match &payer {
        Payer::Character { actor } => *actor,
        Payer::Corporation { corporation, .. } => *corporation,
        Payer::Alliance { alliance, .. } => *alliance,
        Payer::Automatic { owner } => owner.id(),
    }).await?;
    let (alliances, mut corps, characters) = settlement.locks.clone();
    if corporation::is_player_corp(r.creditor_id) {
        corps.push(r.creditor_id);
        corps.sort_unstable();
        corps.dedup();
    }
    if !registry::lock_admission(tx, &alliances, &corps, &characters).await.map_err(db_err)? {
        return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
    }
    // Re-read inside the lock and re-verify every authority fact.
    let Some(r) = bills_dao::get(tx, bill).await.map_err(db_err)? else {
        return Err(notify_error(messages::BILL_ALREADY_PAID_OR_MISSING));
    };
    let settlement = admit(tx, &r, &payer, match &payer {
        Payer::Character { actor } => *actor,
        Payer::Corporation { corporation, .. } => *corporation,
        Payer::Alliance { alliance, .. } => *alliance,
        Payer::Automatic { owner } => owner.id(),
    }).await?;
    let mut current_locks = settlement.locks.clone();
    if corporation::is_player_corp(r.creditor_id) {
        current_locks.1.push(r.creditor_id);
        current_locks.1.sort_unstable();
        current_locks.1.dedup();
    }
    if current_locks != (alliances, corps, characters) {
        return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
    }
    if r.bill_type == BILL_RENTAL {
        let office = r.external_id.ok_or_else(|| notify_error(messages::bills::BILL_TYPE_UNKNOWN))?;
        if !infinity_storage::dao::items::ship::lock_reload_ship(tx, office).await.map_err(db_err)? {
            return Err(notify_error(messages::bills::BILL_RENEWAL_EXPIRED));
        }
    }
    let now = filetime_now();
    if r.bill_type == infinity_core::consts::BILL_TYPE_ALLIANCE_MAINTENANCE {
        if r.period_start.is_none() || r.period_end.is_none() || now >= r.due
            || !infinity_storage::dao::alliances::exists(tx, r.debtor_id).await.map_err(db_err)? {
            return Err(notify_error(messages::bills::BILL_RENEWAL_EXPIRED));
        }
    }
    match &payer {
        Payer::Character { .. } => {}
        Payer::Corporation { actor, corporation, key } => {
            let authority = corporation::load(tx, *actor).await?;
            if !authority.is_some_and(|a| corporation::allows(&a, *corporation, ROLE_ACCOUNTANT)
                && corpwallet::can_take(&a, *corporation, *key)) {
                return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
            }
        }
        Payer::Alliance { actor, alliance, executor, key } => {
            // The debtor is the alliance, the wallet its current executor;
            // the client's selected key is Taken against at the executor.
            if infinity_storage::dao::alliances::executor_corp(tx, *alliance).await.map_err(db_err)? != Some(*executor) {
                return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
            }
            let authority = corporation::load(tx, *actor).await?;
            if !authority.is_some_and(|a| corporation::allows(&a, *executor, ROLE_ACCOUNTANT)
                && corpwallet::can_take(&a, *executor, *key)) {
                return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
            }
        }
        Payer::Automatic { owner } => {
            if !corpwallet::valid_key(settlement.key) {
                return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
            }
            if !bills_dao::settings(tx, owner.id()).await.map_err(db_err)?
                .iter().any(|setting| setting.bill_type == r.bill_type && setting.enabled) {
                return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
            }
            // Re-read the owner's live configuration rather than trusting
            // the scan's snapshot.
            if bills_dao::division(tx, *owner).await.map_err(db_err)? != Some(settlement.key) {
                return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
            }
            if let bills_dao::BillOwner::Alliance(alliance) = owner {
                // The wallet belongs to the alliance's current executor.
                if infinity_storage::dao::alliances::executor_corp(tx, *alliance).await.map_err(db_err)? != settlement.debtor_corp {
                    return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
                }
            }
        }
    }
    let amount: IskAmount = r.amount;
    match settlement.debtor_corp {
        Some(corp) => wallets::corp_debit(tx, outbox, corp, settlement.key, amount).await?,
        None => wallets::debit(tx, outbox, r.debtor_id, amount).await?,
    }
    if corporation::is_player_corp(r.creditor_id) {
        wallets::corp_credit(tx, outbox, r.creditor_id, ACCOUNT_CASH, amount).await?;
    }
    if !bills_dao::claim_paid(tx, &r, now).await.map_err(db_err)? {
        return Err(notify_error(messages::BILL_ALREADY_PAID_OR_MISSING));
    }
    if r.bill_type == BILL_RENTAL {
        // The covered term must still be live: the office remains Active,
        // its deadline is exactly this boundary and the debtor still
        // rents it; payment extends exactly from the boundary, never now.
        let office = r.external_id.ok_or_else(|| notify_error(messages::bills::BILL_TYPE_UNKNOWN))?;
        let period_start = r.period_start.ok_or_else(|| notify_error(messages::bills::BILL_TYPE_UNKNOWN))?;
        let period_end = r.period_end.ok_or_else(|| notify_error(messages::bills::BILL_TYPE_UNKNOWN))?;
        if r.due != period_start
            || period_start.checked_add(infinity_core::consts::RENTAL_DAYS * infinity_core::consts::FILETIME_DAY) != Some(period_end) {
            return Err(notify_error(messages::bills::BILL_TYPE_UNKNOWN));
        }
        if now >= period_start {
            return Err(notify_error(messages::bills::BILL_RENEWAL_EXPIRED));
        }
        let Some(lease) = offices::get(tx, office).await.map_err(db_err)? else {
            return Err(notify_error(messages::bills::BILL_TYPE_UNKNOWN));
        };
        if lease.corporation_id != r.debtor_id || lease.station_id != r.external_id2.unwrap_or(0)
            || lease.rented_until != period_start {
            return Err(notify_error(messages::bills::BILL_TYPE_UNKNOWN));
        }
        if !offices::renew(tx, office, period_start, period_end, now).await.map_err(db_err)? {
            return Err(notify_error(messages::bills::BILL_RENEWAL_EXPIRED));
        }
        if station != Some(lease.station_id) {
            return Err(notify_error(messages::bills::BILL_TYPE_UNKNOWN));
        }
        let members = infinity_storage::dao::characters::members::active_ids(tx, r.debtor_id).await.map_err(db_err)?;
        R::office_rental_notice(outbox, r.debtor_id, office, &members, &guests);
    } else if !SETTLED_BILL_TYPES.contains(&r.bill_type) {
        return Err(notify_error(messages::bills::BILL_TYPE_UNKNOWN));
    }
    if let Some(corp) = settlement.debtor_corp {
        for id in R::management_members(tx, corp).await? {
            outbox.notify_pilot(id, "OnBillReceived", vec![]);
        }
    }
    Ok((r.debtor_id, r.creditor_id, amount))
}
