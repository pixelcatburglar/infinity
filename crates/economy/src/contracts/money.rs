//! Atomic contract wallet legs and client appConst reference types.
//! Uses shared journal credit/debit and the caller's transaction; no separate balances exist.
use infinity_core::isk::{AmountError, IskAmount};
use infinity_service::{call::CallError, outbox::Notifications};
use infinity_storage::{Executor, dao::wallets::journal::Entry};
use crate::wallets::{journal, ownership::FinancialOwner, WalletEvents};

/// appConst.refContractAuctionBid through refContractRewardAddedCorp.
pub(super) const AUCTION_BID: i32 = 63;
pub(super) const BID_REFUND: i32 = 64;
pub(super) const COLLATERAL: i32 = 65;
pub(super) const REWARD_REFUND: i32 = 66;
pub(super) const AUCTION_SOLD: i32 = 67;
pub(super) const REWARD: i32 = 68;
pub(super) const COLLATERAL_REFUND: i32 = 69;
pub(super) const COLLATERAL_PAYOUT: i32 = 70;
pub(super) const PRICE: i32 = 71;
pub(super) const BROKER: i32 = 72;
pub(super) const TAX: i32 = 73;
pub(super) const DEPOSIT: i32 = 74;
pub(super) const DEPOSIT_REFUND: i32 = 82;
pub(super) const REWARD_ADDED: i32 = 83;
/// appConst corporate reference variants for outgoing contract money.
const AUCTION_BID_CORP: i32 = 77;
const COLLATERAL_CORP: i32 = 78;
const PRICE_CORP: i32 = 79;
const BROKER_CORP: i32 = 80;
const DEPOSIT_CORP: i32 = 81;
const REWARD_ADDED_CORP: i32 = 84;

pub(super) fn amount(cents: i128) -> Result<IskAmount, CallError> {
    IskAmount::from_cents(cents).ok_or_else(|| AmountError.into())
}

fn entry(owner: FinancialOwner, counterparty: i64, actor: i64, id: i64, mut kind: i32, now: i64, outgoing: bool) -> Entry<'static> {
    if outgoing && infinity_service::corporation::is_player_corp(owner.id) {
        kind = match kind { AUCTION_BID => AUCTION_BID_CORP, COLLATERAL => COLLATERAL_CORP,
            PRICE => PRICE_CORP, BROKER => BROKER_CORP, DEPOSIT => DEPOSIT_CORP,
            REWARD_ADDED => REWARD_ADDED_CORP, _ => kind };
    }
    Entry { actor_id: actor, entry_type_id: kind,
        owner_id1: if outgoing { owner.id } else { counterparty },
        owner_id2: if outgoing { counterparty } else { owner.id }, reference_id: id,
        created_at: now, description: "", market_transaction_id: None, order_id: None, side: 0 }
}

pub(super) async fn debit(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), owner: FinancialOwner, cents: i128, id: i64, kind: i32, counterparty: i64, actor: i64, now: i64) -> Result<(), CallError> {
    journal::debit(ex, outbox, owner, amount(cents)?, &entry(owner, counterparty, actor, id, kind, now, true)).await
}
pub(super) async fn credit(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), owner: FinancialOwner, cents: i128, id: i64, kind: i32, counterparty: i64, actor: i64, now: i64) -> Result<(), CallError> {
    journal::credit(ex, outbox, owner, amount(cents)?, &entry(owner, counterparty, actor, id, kind, now, false)).await
}
