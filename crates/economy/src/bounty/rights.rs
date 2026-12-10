//! Closed kill-right authorization, sales, money transfer and durable notices.
//! Mirrors bountySvc/killRightMgr using rights and wallet rows; suspect timers and scheduler execution stay upper.
use infinity_service::{call::{db_err, notify_error, user_error, CallError, CallResult}, values::keyval, outbox::Notifications};
use infinity_storage::{Executor, dao::kill_rights as dao};
use infinity_core::{messages, time::filetime_ticks_from_seconds};
use crate::{market, wallets::{self, WalletEvents}};
use super::placement as bounties;
use marshal::Value;
use std::future::Future;
fn optional(id: Option<i64>) -> Value { id.map(Value::Int).unwrap_or(Value::None) }
/// Client notificationconst kill-right group and types.
const GROUP: i32 = 4;
const SOLD_RESTRICTED: i32 = 115;
const SOLD_OPEN: i32 = 116;
const CREATED: i32 = 117;
const USED: i32 = 118;
const CANCEL_RESTRICTED: i32 = 119;
const CANCEL_OPEN: i32 = 120;
pub const EXPIRY_KIND: &str = "kill-right-expiry";
/// Exclusive storage limit of a nonnegative NUMERIC(36,2) sale price.
const PRICE_STORAGE_LIMIT: f64 = 1e34;
/// Client appConst.refKillRightBuy.
const REF_KILL_RIGHT_BUY: i32 = 116;

pub fn row(r: &dao::KillRight) -> Value {
    keyval([("killRightID", Value::Int(r.kill_right_id)), ("fromID", Value::Int(r.from_id)),
        ("toID", Value::Int(r.to_id)), ("expiryTime", Value::Int(r.expiry)),
        ("price", r.price.map(Value::Float).unwrap_or(Value::None)), ("restrictedTo", optional(r.restricted_to))])
}
fn error(key: &str) -> CallError { user_error(key, vec![]) }
fn expired() -> CallError { error(messages::MSG_KILL_RIGHT_EXPIRED) }
fn invalid() -> CallError { error(messages::MSG_NO_VALID_KILL_RIGHT) }
fn deadline(now: i64) -> i64 { now + filetime_ticks_from_seconds(infinity_config::game().bounty.kill_right_suspect_secs) }

pub fn sale_price(price: f64) -> Option<f64> {
    if !price.is_finite() { return None; }
    let price = market::round2(price);
    (price.is_finite() && (0.0..PRICE_STORAGE_LIMIT).contains(&price)).then_some(price)
}

async fn used(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), right: &dao::KillRight) -> Result<(), CallError> {
    let mut recipients = vec![right.from_id, right.to_id];
    if let Some(actor) = right.activated_by { recipients.push(actor); }
    recipients.sort_unstable(); recipients.dedup();
    for receiver in recipients { outbox.notify_pilot(receiver, "OnKillRightUsed", vec![Value::Int(right.kill_right_id), Value::Int(right.to_id)]); }
    infinity_service::notifications::post(tx, outbox, right.from_id, USED, GROUP, right.to_id, &format!("{{charID: {}}}", right.to_id)).await
}
pub async fn consume(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), target: i64, now: i64) -> Result<(), CallError> {
    for right in dao::consume_active(tx, target, now).await.map_err(db_err)? { used(tx, outbox, &right).await?; }
    Ok(())
}

pub async fn sell_in(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), me: i64, id: i64, price: f64, restriction: Option<i64>, now: i64) -> CallResult {
    let original = dao::get(tx, id).await.map_err(db_err)?.ok_or_else(expired)?;
    if original.from_id != me { return Err(notify_error(messages::bounty::NOT_RIGHT_OWNER)); }
    if original.expiry <= now || original.used_at.is_some() { return Err(expired()); }
    if let Some(target) = restriction {
        if infinity_storage::dao::characters::social::owners(tx, &[target], bounties::CHARACTER as i64, bounties::CORPORATION as i64, bounties::ALLIANCE as i64).await.map_err(db_err)?.is_empty() { return Err(notify_error(messages::bounty::INVALID_RESTRICTION)); }
    }
    let right = dao::sell(tx, id, me, price, restriction, now).await.map_err(db_err)?.ok_or_else(invalid)?;
    let (type_id, data) = match restriction {
        Some(target) => (SOLD_RESTRICTED, format!("{{charID: {me}, price: {price}, toEntityID: {target}}}")),
        None => (SOLD_OPEN, format!("{{charID: {me}, price: {price}}}")),
    };
    infinity_service::notifications::post(tx, outbox, right.to_id, type_id, GROUP, me, &data).await?;
    Ok(Value::list([row(&right)]))
}
pub async fn cancel_in(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), me: i64, id: i64, target: i64, now: i64) -> CallResult {
    let original = dao::get(tx, id).await.map_err(db_err)?.ok_or_else(expired)?;
    if original.from_id != me { return Err(notify_error(messages::bounty::NOT_RIGHT_OWNER)); }
    if original.expiry <= now || original.used_at.is_some() { return Err(expired()); }
    let prior = dao::cancel(tx, id, me, target, now).await.map_err(db_err)?.ok_or_else(invalid)?;
    if prior.price.is_some() {
        let (type_id, data) = match prior.restricted_to {
            Some(restriction) => (CANCEL_RESTRICTED, format!("{{charID: {me}, toEntityID: {restriction}}}")),
            None => (CANCEL_OPEN, format!("{{charID: {me}}}")),
        };
        infinity_service::notifications::post(tx, outbox, target, type_id, GROUP, me, &data).await?;
    }
    Ok(Value::None)
}
pub async fn buy_in(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), me: i64, id: i64, price: f64, viewers: &[i64], now: i64) -> Result<(i64, Option<i64>, bool), CallError> {
    let old = dao::get(tx, id).await.map_err(db_err)?.ok_or_else(expired)?;
    if old.expiry <= now || old.used_at.is_some() { return Err(expired()); }
    let listed = old.price.ok_or_else(|| error(messages::MSG_KILL_RIGHT_NOT_FOR_SALE))?;
    if !price.is_finite() || price != listed || me == old.from_id { return Err(invalid()); }
    let buyback = me == old.to_id;
    let right = dao::buy(tx, id, price, me, &viewers, now, deadline(now), buyback).await.map_err(db_err)?.ok_or_else(invalid)?;
    let amount = infinity_core::isk::IskAmount::from_isk(price)?;
    let entry = infinity_storage::dao::wallets::journal::Entry {
        actor_id: me, entry_type_id: REF_KILL_RIGHT_BUY, owner_id1: me, owner_id2: old.from_id,
        reference_id: old.to_id, created_at: now, description: "Kill right purchase",
        market_transaction_id: None, order_id: None, side: 0,
    };
    let receipt = infinity_storage::dao::wallets::journal::Entry { side: 1, ..entry };
    if me < old.from_id {
        wallets::journal::debit(tx, outbox, wallets::ownership::FinancialOwner::cash(me), amount, &entry).await?;
        wallets::journal::credit(tx, outbox, wallets::ownership::FinancialOwner::cash(old.from_id), amount, &receipt).await?;
    } else {
        wallets::journal::credit(tx, outbox, wallets::ownership::FinancialOwner::cash(old.from_id), amount, &receipt).await?;
        wallets::journal::debit(tx, outbox, wallets::ownership::FinancialOwner::cash(me), amount, &entry).await?;
    }
    outbox.notify_pilot(old.from_id, "OnKillRightForYouSold", vec![Value::Int(id)]);
    if buyback { used(tx, outbox, &right).await?; }
    Ok((right.to_id, right.activated_until, buyback))
}
pub async fn activate_in(tx: &(impl Executor + ?Sized), me: i64, id: i64, now: i64) -> Result<(i64, Option<i64>), CallError> {
    let right = dao::get(tx, id).await.map_err(db_err)?.ok_or_else(expired)?;
    if right.expiry <= now || right.used_at.is_some() { return Err(expired()); }
    let right = dao::activate(tx, id, me, now, deadline(now)).await.map_err(db_err)?.ok_or_else(invalid)?;
    Ok((right.to_id, right.activated_until))
}
pub trait ExpiryScheduler {
    fn schedule(ex: &(impl Executor + ?Sized), id: i64, expiry: i64) -> impl Future<Output = Result<(), CallError>> + Send;
}
pub async fn earn_in<R: ExpiryScheduler>(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), from: i64, to: i64, now: i64, expiry: i64) -> Result<(), CallError> {
    if let Some(right) = dao::create(tx, from, to, now, expiry).await.map_err(db_err)? {
        let id = right.kill_right_id;
        R::schedule(tx, id, expiry).await?;
        for receiver in [from, to] { outbox.notify_pilot(receiver, "OnKillRightCreated", vec![Value::Int(id), Value::Int(from), Value::Int(to), Value::Int(expiry)]); }
        infinity_service::notifications::post(tx, outbox, from, CREATED, GROUP, to, &format!("{{charID: {to}}}")).await?;
    }
    Ok(())
}
#[cfg(test)] mod tests;
