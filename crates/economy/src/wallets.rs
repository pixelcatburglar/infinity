//! Shared exact character and corporation wallet operations.
//! Uses game.characters and game.corp_wallets through the DAOs; callers own transactions.
//! Nonzero successful mutations enqueue notifications and durable wallet events.

pub mod ownership;
pub mod journal;

use infinity_service::call::{db_err, notify_error, user_error, CallError};
use infinity_service::corporation::is_player_corp;
use infinity_core::consts::ACCOUNT_CASH;
use infinity_storage::dao::wallets::{characters, corporations, WalletMutation};
use infinity_storage::Executor;
use infinity_service::outbox::Notifications;
use infinity_core::isk::{AmountError, IskAmount, personal_client_cap, corporation_client_cap, parse_decimal_coefficient, MAX_JOURNAL_CENTS};
use infinity_core::messages;
use marshal::Value;

pub trait WalletEvents: Send {
    fn wallet_changed(&mut self, owner_id: i64, account_key: i32, balance: IskAmount, delta: IskAmount);
}

pub async fn balance(db: &(impl Executor + ?Sized), char_id: i64) -> Result<IskAmount, CallError> {
    characters::balance(db, char_id).await.map_err(db_err)
}
pub async fn corp_balance(db: &(impl Executor + ?Sized), corp: i64, key: i32) -> Result<IskAmount, CallError> {
    corporations::balance(db, corp, key).await.map_err(db_err)
}
pub fn not_enough_money(have: IskAmount, amount: IskAmount) -> CallError {
    not_enough_money_with_cap(have, amount, personal_client_cap())
}
/// The refusal displays values using the same owner-specific cap as balances.
pub fn not_enough_money_with_cap(have: IskAmount, amount: IskAmount, cap: IskAmount) -> CallError {
    user_error(messages::MSG_NOT_ENOUGH_MONEY, vec![("balance".into(), Value::Float(have.client_isk(cap))), ("amount".into(), Value::Float(amount.client_isk(cap)))])
}
fn outcome(result: WalletMutation, amount: IskAmount, cap: IskAmount) -> Result<IskAmount, CallError> {
    match result {
        WalletMutation::Applied(balance) => Ok(balance),
        WalletMutation::Insufficient(have) => Err(not_enough_money_with_cap(have, amount, cap)),
        WalletMutation::Overflow => Err(notify_error(messages::wallets::AMOUNT_TOO_LARGE)),
        WalletMutation::Missing => Err(db_err(anyhow::anyhow!("wallet owner missing"))),
    }
}
fn validate(amount: IskAmount) -> Result<(), CallError> {
    if amount.is_negative() { Err(AmountError.into()) } else { Ok(()) }
}
pub async fn credit(db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), char_id: i64, amount: IskAmount) -> Result<(), CallError> {
    validate(amount)?;
    if amount.is_zero() { return Ok(()); }
    let balance = outcome(characters::credit(db, char_id, amount).await.map_err(db_err)?, amount, personal_client_cap())?;
    announce(db, outbox, ownership::FinancialOwner::cash(char_id), balance).await?;
    outbox.wallet_changed(char_id, ACCOUNT_CASH, balance, amount);
    Ok(())
}
pub async fn debit(db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), char_id: i64, amount: IskAmount) -> Result<(), CallError> {
    validate(amount)?;
    if amount.is_zero() { return Ok(()); }
    let balance = outcome(characters::debit(db, char_id, amount).await.map_err(db_err)?, amount, personal_client_cap())?;
    announce(db, outbox, ownership::FinancialOwner::cash(char_id), balance).await?;
    outbox.wallet_changed(char_id, ACCOUNT_CASH, balance, amount.checked_neg().ok_or(AmountError)?);
    Ok(())
}
fn key_name(key: i32) -> String {
    match key - ACCOUNT_CASH { 0 => "cash".to_string(), n => format!("cash{}", n + 1) }
}
async fn announce(db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner: ownership::FinancialOwner, balance: IskAmount) -> Result<(), CallError> {
    if is_player_corp(owner.id) {
        let ids = super::corpwallet::readable_members(db, owner.id, owner.wallet_key).await?;
        if ids.is_empty() { return Ok(()); }
        let name = key_name(owner.wallet_key);
        let projected = balance.client_isk(corporation_client_cap());
        for id in ids { outbox.notify_pilot(id, "OnAccountChange", vec![Value::str(&name), Value::Int(owner.id), Value::Float(projected)]); }
    } else {
        outbox.notify_pilot(owner.id, "OnAccountChange", vec![Value::str(key_name(owner.wallet_key)), Value::Int(owner.id), Value::Float(balance.client_isk(personal_client_cap()))]);
    }
    Ok(())
}
pub async fn corp_credit(db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), corp: i64, key: i32, amount: IskAmount) -> Result<(), CallError> {
    validate(amount)?;
    if amount.is_zero() || !is_player_corp(corp) { return Ok(()); }
    let balance = outcome(corporations::credit(db, corp, key, amount).await.map_err(db_err)?, amount, corporation_client_cap())?;
    announce(db, outbox, ownership::FinancialOwner { id: corp, wallet_key: key }, balance).await?;
    outbox.wallet_changed(corp, key, balance, amount);
    Ok(())
}
pub async fn corp_debit(db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), corp: i64, key: i32, amount: IskAmount) -> Result<(), CallError> {
    validate(amount)?;
    if amount.is_zero() { return Ok(()); }
    let balance = outcome(corporations::debit(db, corp, key, amount).await.map_err(db_err)?, amount, corporation_client_cap())?;
    announce(db, outbox, ownership::FinancialOwner { id: corp, wallet_key: key }, balance).await?;
    outbox.wallet_changed(corp, key, balance, amount.checked_neg().ok_or(AmountError)?);
    Ok(())
}

/// Validate a numeric(37,2) journal snapshot and project it symmetrically.
pub fn journal_balance_client_isk(value: &str, cap: IskAmount) -> Result<f64, AmountError> {
    let cents = parse_decimal_coefficient(value, MAX_JOURNAL_CENTS)?;
    Ok(IskAmount::client_cents(cents, cap))
}

#[cfg(test)]
mod tests;
