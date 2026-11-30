//! Shareholder dividends for `eve/client/script/ui/services/corporation/base_corporation.py`.
//! Uses corporation dividend receipts and the shared wallet ledger; member payouts are unsupported.
//! Each recipient's share of the original request is floored independently to cents.
use super::*;
use infinity_storage::dao::corporations::{dividends as dao, shares};
use infinity_core::messages::corporations as text;


pub async fn payout_core(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + infinity_economy::wallets::WalletEvents), op: i64, actor: i64, bound: i64, amount: f64, now: i64) -> Result<(), CallError> {
    if dao::receipt_exists(tx, op).await.map_err(db_err)? { return Ok(()); }
    if !amount.is_finite() || amount <= 0.0 { return Err(notify_error(text::INVALID_DIVIDEND)); }
    let (corp, _) = membership(tx, actor).await?;
    if corp != bound || !permissions::is_active_ceo(tx, actor, corp).await? || !infinity_economy::corpwallet::may_take(tx, actor, corp, ACCOUNT_CASH).await? {
        return Err(notify_error(text::DIVIDEND_AUTHORITY_REQUIRED));
    }
    if !shares::lock_issuer(tx, corp).await.map_err(db_err)? { return Err(notify_error(text::DIVIDEND_AUTHORITY_REQUIRED)); }
    let (fresh_corp, _) = membership(tx, actor).await?;
    if fresh_corp != corp || bound != fresh_corp || !permissions::is_active_ceo(tx, actor, fresh_corp).await? || !infinity_economy::corpwallet::may_take(tx, actor, fresh_corp, ACCOUNT_CASH).await? {
        return Err(notify_error(text::DIVIDEND_AUTHORITY_REQUIRED));
    }
    if !dao::claim(tx, op, corp, ACCOUNT_CASH, amount, actor, now).await.map_err(db_err)? { return Ok(()); }
    let Some(allocations) = dao::allocate(tx, op, corp, amount).await.map_err(db_err)? else { return Err(notify_error(text::INVALID_DIVIDEND)); };
    if allocations.is_empty() { return Err(notify_error(text::NO_DIVIDEND_RECIPIENTS)); }
    let total = dao::distributed(tx, op).await.map_err(db_err)?;
    infinity_economy::wallets::corp_debit(tx, outbox, corp, ACCOUNT_CASH, infinity_core::isk::IskAmount::from_isk(total)?).await?;
    for allocation in allocations {
        let amount = infinity_core::isk::IskAmount::from_isk(allocation.amount)?;
        if allocation.corporation { infinity_economy::wallets::corp_credit(tx, outbox, allocation.holder_id, ACCOUNT_CASH, amount).await?; }
        else { infinity_economy::wallets::credit(tx, outbox, allocation.holder_id, amount).await?; }
    }
    Ok(())
}

