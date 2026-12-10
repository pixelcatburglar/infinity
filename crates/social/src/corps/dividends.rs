//! Shareholder and equal-member dividends for
//! `eve/client/script/ui/services/corporation/base_corporation.py`.
//! Uses dividend receipts, the shared wallet ledger and durable notifications.
//! Each recipient's allocation is floored independently to cents; no other payout modes.
use super::*;
use infinity_storage::dao::corporations::{dividends as dao, shares};
use infinity_core::messages::corporations as text;
use infinity_economy::wallets::{journal, ownership::FinancialOwner};
use infinity_storage::dao::wallets::journal::Entry;
use infinity_core::isk::IskAmount;
/// Client appConst.refCorporationDividendPayment.
const REF_DIVIDEND: i32 = 38;
/// Client inventorycommon.const.ownerBank.
const OWNER_BANK: i64 = 2;


pub async fn payout_core(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + infinity_economy::wallets::WalletEvents), op: i64, actor: i64, bound: i64, pay_shareholders: bool, amount: f64, now: i64) -> Result<(), CallError> {
    if dao::receipt_exists(tx, op).await.map_err(db_err)? { return Ok(()); }
    if !amount.is_finite() || amount <= 0.0 { return Err(notify_error(text::INVALID_DIVIDEND)); }
    if !shares::lock_issuer(tx, bound).await.map_err(db_err)? { return Err(notify_error(text::DIVIDEND_AUTHORITY_REQUIRED)); }
    let (corp, _) = membership(tx, actor).await?;
    if corp != bound || !permissions::is_active_ceo(tx, actor, corp).await? || !infinity_economy::corpwallet::may_take(tx, actor, corp, ACCOUNT_CASH).await? {
        return Err(notify_error(text::DIVIDEND_AUTHORITY_REQUIRED));
    }
    if !pay_shareholders {
        return payout_members(tx, outbox, op, actor, corp, amount, now).await;
    }
    if !dao::claim(tx, op, corp, ACCOUNT_CASH, amount, actor, now, true).await.map_err(db_err)? { return Ok(()); }
    let Some(allocations) = dao::allocate(tx, op, corp, amount).await.map_err(db_err)? else { return Err(notify_error(text::INVALID_DIVIDEND)); };
    if allocations.is_empty() { return Err(notify_error(text::NO_DIVIDEND_RECIPIENTS)); }
    let total = dao::distributed(tx, op).await.map_err(db_err)?;
    journal::debit(tx, outbox, FinancialOwner::cash(corp), infinity_core::isk::IskAmount::from_isk(total)?, &Entry {
        actor_id: actor, entry_type_id: REF_DIVIDEND, owner_id1: corp, owner_id2: OWNER_BANK,
        reference_id: corp, created_at: now, description: "Shareholder dividends",
        market_transaction_id: None, order_id: None, side: 0,
    }).await?;
    for allocation in allocations {
        let amount = infinity_core::isk::IskAmount::from_isk(allocation.amount)?;
        journal::credit(tx, outbox, FinancialOwner::cash(allocation.holder_id), amount, &Entry {
            actor_id: actor, entry_type_id: REF_DIVIDEND, owner_id1: corp, owner_id2: allocation.holder_id,
            reference_id: corp, created_at: now, description: "Shareholder dividend",
            market_transaction_id: None, order_id: None, side: 1,
        }).await?;
        if !allocation.corporation && !amount.is_zero() {
            notification(tx, outbox, corp, allocation.holder_id, false, amount).await?;
        }
    }
    Ok(())
}

async fn payout_members(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + infinity_economy::wallets::WalletEvents), op: i64, actor: i64, corp: i64, requested: f64, now: i64) -> Result<(), CallError> {
    let members = dao::members(tx, corp, requested).await.map_err(db_err)?;
    if members.character_ids.is_empty() { return Err(notify_error(text::NO_DIVIDEND_RECIPIENTS)); }
    // floor(floor(request * 100) / members) equals independently flooring each share.
    let requested_cents = IskAmount::parse_decimal(&members.requested).map_err(|_| notify_error(text::INVALID_DIVIDEND))?.cents();
    let count = i64::try_from(members.character_ids.len()).map_err(db_err)?;
    let each = IskAmount::from_cents(requested_cents / i128::from(count)).ok_or_else(|| notify_error(text::INVALID_DIVIDEND))?;
    if each.is_zero() { return Err(notify_error(text::INVALID_DIVIDEND)); }
    let total = each.checked_mul(count).ok_or_else(|| notify_error(text::INVALID_DIVIDEND))?;
    if !dao::claim(tx, op, corp, ACCOUNT_CASH, requested, actor, now, false).await.map_err(db_err)? { return Ok(()); }
    journal::debit(tx, outbox, FinancialOwner::cash(corp), total, &Entry {
        actor_id: actor, entry_type_id: REF_DIVIDEND, owner_id1: corp, owner_id2: OWNER_BANK,
        reference_id: corp, created_at: now, description: text::MEMBER_DIVIDENDS,
        market_transaction_id: None, order_id: None, side: 0,
    }).await?;
    for member in members.character_ids {
        dao::record_member(tx, op, member, each).await.map_err(db_err)?;
        journal::credit(tx, outbox, FinancialOwner::cash(member), each, &Entry {
            actor_id: actor, entry_type_id: REF_DIVIDEND, owner_id1: corp, owner_id2: member,
            reference_id: corp, created_at: now, description: text::MEMBER_DIVIDEND,
            market_transaction_id: None, order_id: None, side: 1,
        }).await?;
        notification(tx, outbox, corp, member, true, each).await?;
    }
    dao::record_distributed(tx, op, total).await.map_err(db_err)?;
    Ok(())
}

/// Client notificationconst.notificationTypeCorpDividendMsg and groupCorp.
const NOTIFICATION_DIVIDEND: i32 = 23;
const NOTIFICATION_GROUP_CORP: i32 = 3;

async fn notification(tx: &(impl Executor + ?Sized), outbox: &mut impl Notifications, corp: i64, receiver: i64, members: bool, amount: IskAmount) -> Result<(), CallError> {
    let data = format!("isMembers: {members}\ncorpID: {corp}\namount: {}\n", amount.decimal());
    infinity_service::notifications::post(tx, outbox, receiver, NOTIFICATION_DIVIDEND, NOTIFICATION_GROUP_CORP, corp, &data).await
}

