//! Account balances, cash transfers and canonical wallet journal reads.
//! Mirrors `eve/client/script/ui/services/accountsvc.py` GetTransactions and
//! GetEntryTypes, and corporation wallet division and balance calls.
//! Uses SDE accounting types and character, corporation wallet, account and journal
//! tables through DAOs. The client's GetTransactions List<KeyVal> supports the
//! last thirty days or a calendar month; legacy journal RPCs are not supported.
//! Amounts and balances are projected to the personal or corporation client cap.
use infinity_service::call::{db_err, notify_error, user_error, Call, CallError, CallResult};
use infinity_service::values::keyval;
use infinity_service::corporation::is_player_corp;
use crate::corpwallet::{may_read, may_take, valid_key, DIVISIONS};
use crate::wallets::{corp_balance, WalletEvents, ownership::FinancialOwner};
use infinity_core::time::filetime_now;
use infinity_core::consts::{ACCOUNT_CASH, FILETIME_DAY, wallets::REF_PLAYER_DONATION, UE_LOC};
use infinity_core::isk::{IskAmount, personal_client_cap, corporation_client_cap};
use infinity_storage::dao::wallets::{characters, journal::{self, Entry, Period, Row}};
use infinity_storage::{Executor, transaction::TransactionContext};
use infinity_service::outbox::Notifications;
use std::future::Future;
use infinity_core::messages;
use marshal::Value;
use tracing::info;

/// Client journal's Last30Days option.
const JOURNAL_DAYS: i64 = 30;
/// FILETIME starts in 1601; the server accepts Gregorian dates through year 9999.
const MIN_YEAR: i64 = 1601;
/// Server-supported Gregorian range ends at year 9999.
const MAX_YEAR: i64 = 9999;
/// Gregorian calendar months are numbered 1 through 12.
const MAX_MONTH: i64 = 12;
/// Client eve/common/lib/appConst.py refCorporationAccountWithdrawal.
const REF_CORPORATION_ACCOUNT_WITHDRAWAL: i32 = 37;

fn denied() -> CallError {
    user_error(messages::MSG_CRP_ACCESS_DENIED, vec![("reason".into(), Value::tuple([Value::Int(UE_LOC), Value::str(messages::account::NO_WALLET_DIVISION_ACCESS)]))])
}
fn optional_key(value: Option<&Value>) -> Result<Option<i32>, CallError> {
    match value {
        None | Some(Value::None) => Ok(None),
        Some(v) => v.as_int().and_then(|n| i32::try_from(n).ok()).filter(|&k| valid_key(k)).map(Some).ok_or_else(denied),
    }
}
fn period(year: Option<&Value>, month: Option<&Value>) -> Result<Period, CallError> {
    match (year, month) {
        (Some(Value::None), Some(Value::None)) => Ok(Period::Since(filetime_now() - JOURNAL_DAYS * FILETIME_DAY)),
        (Some(y), Some(m)) => match (y.as_int(), m.as_int()) {
            (Some(y), Some(m)) if (MIN_YEAR..=MAX_YEAR).contains(&y) && (1..=MAX_MONTH).contains(&m) => Ok(Period::Month { year: y as i32, month: m as i32 }),
            _ => Err(notify_error(messages::account::INVALID_JOURNAL_DATE)),
        },
        _ => Err(notify_error(messages::account::INVALID_JOURNAL_DATE)),
    }
}
fn journal_row(r: Row, cap: IskAmount) -> Result<Value, CallError> {
    Ok(keyval([( "transactionID", Value::Int(r.transaction_id)), ("transactionDate", Value::Int(r.date)), ("entryTypeID", Value::Int(r.entry_type_id.into())), ("ownerID1", Value::Int(r.owner1)), ("ownerID2", Value::Int(r.owner2)), ("referenceID", Value::Int(r.reference_id)), ("amount", Value::Float(r.amount.client_isk(cap))), ("balance", Value::Float(super::wallets::journal_balance_client_isk(&r.balance, cap).map_err(db_err)?)), ("description", Value::unicode(r.description))]))
}
async fn transfer(db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), from: FinancialOwner, to: FinancialOwner, amount: IskAmount, entry: &Entry<'_>) -> Result<(), CallError> {
    if !is_player_corp(to.id) && !characters::recipient_exists(db, to.id).await.map_err(db_err)? {
        return Err(notify_error(messages::TRANSFER_RECIPIENT_NOT_PLAYER));
    }
    super::wallets::journal::transfer(db, outbox, from, to, amount, entry).await
}
fn transfer_description(call: &Call<'_>, corporate: bool) -> String {
    let reason = call.kwargs.get("reason").or_else(|| if corporate { None } else { call.args.get(2) }).and_then(Value::as_text).unwrap_or_default();
    if reason.is_empty() { return String::new(); }
    // JSON flow mappings are valid YAML for GetDerivedTransactions and
    // GetTransactionHint. Escape YAML's additional non-printable/line-break
    // characters as well, preserving arbitrary player text under DESC.
    use std::fmt::Write;
    let mut description = String::with_capacity(reason.len() + "{\"DESC\":\"\"}".len());
    description.push_str("{\"DESC\":\"");
    for ch in reason.chars() {
        match ch {
            '\\' => description.push_str("\\\\"),
            '"' => description.push_str("\\\""),
            ch if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}') => {
                write!(description, "\\u{:04x}", u32::from(ch)).expect("writing to a String cannot fail");
            },
            ch => description.push(ch),
        }
    }
    description.push_str("\"}");
    description
}
fn transfer_entry(description: &str, actor: i64, from: i64, to: i64, corporate: bool) -> Entry<'_> {
    Entry { actor_id: actor, entry_type_id: if corporate { REF_CORPORATION_ACCOUNT_WITHDRAWAL } else { REF_PLAYER_DONATION }, owner_id1: from, owner_id2: to, reference_id: if corporate { actor } else { 0 }, created_at: filetime_now(), description, market_transaction_id: None, order_id: None, side: 0 }
}
fn amount_arg(call: &Call<'_>, i: usize) -> f64 {
    call.args.get(i).and_then(|v| v.as_float().or_else(|| v.as_int().map(|i| i as f64))).unwrap_or(0.0)
}
fn key_kwarg(call: &Call<'_>, name: &str, i: usize) -> Result<Option<i32>, CallError> {
    optional_key(call.kwargs.get(name).or_else(|| call.args.get(i)))
}

pub async fn dispatch<C, O, D, DFut>(db: &C, sde: &infinity_sde::Sde, me: i64, corp: i64, selected_key: Option<i64>, user_id: i64, call: &Call<'_>, dispatch: D) -> Option<CallResult>
where
    C: TransactionContext<O>,
    O: Default + Notifications + WalletEvents,
    D: FnOnce((), O) -> DFut + Send,
    DFut: Future<Output = Result<(), CallError>> + Send,
{
    if call.service != "account" { return None; }
    Some(match call.method {
        "GetCashBalance" => async {
            if call.args.first().and_then(|v| v.as_int()).unwrap_or(0) == 0 { return super::wallets::balance(db, me).await.map(|v| Value::Float(v.client_isk(personal_client_cap()))); }
            let key = optional_key(call.kwargs.get("accountKey").or_else(|| call.args.get(1)))?;
            if !may_read(db, me, corp, key).await? { return Err(denied()); }
            let selected = match key {
                Some(k) => k,
                None => match selected_key {
                    None => ACCOUNT_CASH,
                    Some(k) => i32::try_from(k).ok().filter(|&k| valid_key(k)).ok_or_else(denied)?,
                },
            };
            corp_balance(db, corp, selected).await.map(|v| Value::Float(v.client_isk(corporation_client_cap())))
        }.await,
        "GetWalletDivisionsInfo" => async {
            if !is_player_corp(corp) { return Ok(Value::list([])); }
            let mut out = Vec::new();
            for key in ACCOUNT_CASH..ACCOUNT_CASH + DIVISIONS {
                let balance = if may_read(db, me, corp, Some(key)).await? { corp_balance(db, corp, key).await?.client_isk(corporation_client_cap()) } else { 0.0 };
                out.push(keyval([("key", Value::Int(key.into())), ("balance", Value::Float(balance))]));
            }
            Ok(Value::List(out))
        }.await,
        "GetTransactions" => async {
            let key = optional_key(call.args.first())?;
            let when = period(call.args.get(1), call.args.get(2))?;
            let is_corp = call.args.get(3).and_then(|v| v.as_int()).unwrap_or(0) != 0 || matches!(call.args.get(3), Some(Value::Bool(true)));
            let owner = if is_corp {
                if !may_read(db, me, corp, key).await? { return Err(denied()); }
                corp
            } else {
                if key != Some(ACCOUNT_CASH) { return Err(notify_error(messages::account::INVALID_ACCOUNT_KEY)); }
                me
            };
            let cap = if is_corp { corporation_client_cap() } else { personal_client_cap() };
            let rows = journal::list(db, owner, key, when).await.map_err(db_err)?;
            Ok(Value::list(rows.into_iter().map(|row| journal_row(row, cap)).collect::<Result<Vec<_>, _>>()?))
        }.await,
        "GetEntryTypes" => Ok(Value::list(sde.accounting.iter().map(|e| keyval([("entryTypeID", Value::Int(e.id.into())), ("entryTypeNameID", Value::Int(e.name_id.into()))])))),
        "GiveCash" => {
            let to = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
            let amount = amount_arg(call, 1);
            if amount <= 0.0 || to == me { return Some(Err(notify_error(messages::TRANSFER_INVALID))); }
            let amount = match IskAmount::from_isk(amount) { Ok(v) if !v.is_zero() => v, Ok(_) => return Some(Err(notify_error(messages::TRANSFER_INVALID))), Err(e) => return Some(Err(e.into())) };
            let to_key = match key_kwarg(call, "toAccountKey", 3) { Ok(key) => key.unwrap_or(ACCOUNT_CASH), Err(e) => return Some(Err(e)) };
            let recipient = FinancialOwner { id: to, wallet_key: if is_player_corp(to) { to_key } else { ACCOUNT_CASH } };
            let description = std::sync::Arc::new(transfer_description(call, false));
            let _trading = super::market::lock().await;
            let result = db.transaction(
                |tx, outbox: &mut O| {
                    let description = std::sync::Arc::clone(&description);
                    Box::pin(async move {
                        let entry = transfer_entry(&description, me, me, to, false);
                        transfer(tx, outbox, FinancialOwner::cash(me), recipient, amount, &entry).await
                    })
                },
                dispatch,
            ).await;
            result.map(|()| { info!(target: "infinity_server::services::account", user = user_id, "{me} gave {} ISK to {to}", amount.decimal()); Value::Bool(true) })
        }
        "GiveCashFromCorpAccount" => {
            let to = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
            let amount = amount_arg(call, 1);
            let from_key = match key_kwarg(call, "fromAccountKey", 2) { Ok(key) => key.unwrap_or(ACCOUNT_CASH), Err(e) => return Some(Err(e)) };
            let to_key = match key_kwarg(call, "toAccountKey", 3) { Ok(key) => key.unwrap_or(ACCOUNT_CASH), Err(e) => return Some(Err(e)) };
            if amount <= 0.0 || (to == corp && to_key == from_key) { return Some(Err(notify_error(messages::TRANSFER_INVALID))); }
            let amount = match IskAmount::from_isk(amount) { Ok(v) if !v.is_zero() => v, Ok(_) => return Some(Err(notify_error(messages::TRANSFER_INVALID))), Err(e) => return Some(Err(e.into())) };
            let recipient = FinancialOwner { id: to, wallet_key: if is_player_corp(to) { to_key } else { ACCOUNT_CASH } };
            let description = std::sync::Arc::new(transfer_description(call, true));
            let _trading = super::market::lock().await;
            let result = db.transaction(
                |tx, outbox: &mut O| {
                    let description = std::sync::Arc::clone(&description);
                    Box::pin(async move {
                        let entry = transfer_entry(&description, me, corp, to, true);
                        if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[corp], &[me]).await.map_err(db_err)?
                            || !may_take(tx, me, corp, from_key).await? {
                            return Err(notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED));
                        }
                        transfer(tx, outbox, FinancialOwner { id: corp, wallet_key: from_key }, recipient, amount, &entry).await
                    })
                },
                dispatch,
            ).await;
            result.map(|()| { info!(target: "infinity_server::services::account", user = user_id, "{me} paid {} ISK from {corp}/{from_key} to {to}", amount.decimal()); Value::None })
        }
        _ => return None,
    })
}
#[cfg(test)]
mod tests;
