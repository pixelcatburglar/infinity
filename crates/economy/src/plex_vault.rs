//! Transaction-local authority for the account PLEX vault used by vgs and vaultManager.
//! Persists exact balances and an append-only ledger in game.accounts and
//! game.plex_vault_transactions; the `kind = 'opening'` baseline is internal and
//! excluded from every ledger read. Committed rows feed the Macho
//! OnAurumChangeFromVgs event and the gateway BalanceChangedNotice, and the
//! gateway vault handlers read them back. Client-facing amounts are the clamped
//! signed projection below; stored balances and deltas stay exact.
use infinity_core::consts::{CLIENT_MAX_SHORT_AMOUNT, PLEX_HUNDREDTHS};
use infinity_storage::{dao::{accounts::plex, characters::persistence}, Executor};
use infinity_service::{call::{db_err, CallError}, outbox::Notifications};
use infinity_core::time::filetime_now;
use marshal::Value;

pub trait PlexNotices: Send {
    fn plex_balance_changed(&mut self, user_id: i64, transaction_id: i64, created: i64, delta: i128, balance_after: i128) -> Result<(), CallError>;
}

/// The numeric(36,0) account storage limit.
const MAX_BALANCE: i128 = 999_999_999_999_999_999_999_999_999_999_999_999;

#[derive(Clone, Copy)]
pub enum VaultChange { Add(i128), Set(i128) }

#[derive(Clone, Copy)]
pub enum VaultKind { StorePurchase, GmSet, GmAdd, InventoryDeposit, MarketWithdrawal, InventoryWithdrawal, DirectTradeWithdrawal { trade_id: i64 }, DailyReward, MarketFill { order_id: i64, trade_id: i64 }, MarketRefund { order_id: i64 } }
impl VaultKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::StorePurchase => "store_purchase", Self::GmSet => "gm_set", Self::GmAdd => "gm_add",
            Self::InventoryDeposit => "inventory_deposit", Self::MarketWithdrawal => "market_withdrawal",
            Self::InventoryWithdrawal => "inventory_withdrawal", Self::DirectTradeWithdrawal { .. } => "direct_trade_withdrawal",
            Self::DailyReward => "daily_reward",
            Self::MarketFill { .. } => "market_fill", Self::MarketRefund { .. } => "market_refund",
        }
    }
    fn market_ids(self) -> (Option<i64>, Option<i64>) {
        match self {
            Self::MarketFill { order_id, trade_id } => (Some(order_id), Some(trade_id)),
            Self::MarketRefund { order_id } => (Some(order_id), None),
            Self::DirectTradeWithdrawal { trade_id } => (None, Some(trade_id)),
            _ => (None, None),
        }
    }
}

#[derive(Clone, Copy)]
pub enum VaultAudience { Account, UnpublishedCaller { character_id: Option<i64> } }

#[derive(Clone, Copy)]
pub struct VaultContext { pub kind: VaultKind, pub item_id: Option<i64>, pub reference: Option<i64> }


pub async fn change_in(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + PlexNotices + ?Sized), user_id: i64, actor_char_id: Option<i64>, change: VaultChange, context: VaultContext, audience: VaultAudience) -> Result<Option<VaultEntry>, CallError> {
    let before_text = plex::balance(ex, user_id).await.map_err(db_err)?;
    let before: i128 = before_text.parse().map_err(|e| CallError::Internal(anyhow::anyhow!("invalid PLEX balance: {e}")))?;
    let Some(after) = next_balance(before, change) else { return Ok(None) };
    let Some(delta) = after.checked_sub(before) else { return Ok(None) };
    let after_text = after.to_string();
    if !plex::update(ex, user_id, &before_text, &after_text).await.map_err(db_err)? { return Ok(None) }
    let now = filetime_now();
    plex::opening(ex, user_id, &before_text, now).await.map_err(db_err)?;
    let (order_id, trade_id) = context.kind.market_ids();
    let transaction_id = plex::append(ex, user_id, actor_char_id, &delta.to_string(), &after_text, context.kind.as_str(), now, context.item_id, context.reference, order_id, trade_id).await.map_err(db_err)?;
    let projected = projected_whole(after);
    let chars = persistence::names(ex, user_id).await.map_err(db_err)?;
    if let VaultAudience::UnpublishedCaller { .. } = audience {
        outbox.notify_client("OnAurumChangeFromVgs", vec![Value::dict([("userid", Value::Int(user_id)), ("balance", Value::Int(projected))])]);
    }
    for character in chars {
        let skip = matches!(audience, VaultAudience::UnpublishedCaller { character_id: Some(id) } if id == character.character_id);
        if !skip {
            outbox.notify_pilot(character.character_id, "OnAurumChangeFromVgs", vec![Value::dict([("userid", Value::Int(user_id)), ("balance", Value::Int(projected))])]);
        }
    }
    outbox.plex_balance_changed(user_id, transaction_id, now, delta, after)?;
    Ok(Some(VaultEntry { balance: after, projected }))
}

pub struct VaultEntry { pub balance: i128, pub projected: i64 }

/// Signed projection to the client whole-PLEX range; storage is unaffected.
fn projected_whole(whole: i128) -> i64 {
    whole.clamp(-i128::from(CLIENT_MAX_SHORT_AMOUNT), i128::from(CLIENT_MAX_SHORT_AMOUNT)) as i64
}
/// The same projection in hundredths for the gateway wire messages.
pub fn projected_cents(whole: i128) -> i64 {
    projected_whole(whole) * PLEX_HUNDREDTHS
}
fn next_balance(before: i128, change: VaultChange) -> Option<i128> {
    let after = match change { VaultChange::Add(delta) => before.checked_add(delta), VaultChange::Set(value) => Some(value) }?;
    (0..=MAX_BALANCE).contains(&after).then_some(after)
}



#[cfg(test)] mod tests;
