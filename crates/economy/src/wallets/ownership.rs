//! Routes economic ownership to character and corporation wallets; there is no direct
//! client service or client module mirror. Uses game.characters and game.corp_wallets
//! through wallet APIs; callers handle authorization and journaling.

use infinity_core::consts::ACCOUNT_CASH;
use infinity_storage::Executor;
use infinity_service::outbox::Notifications;
use infinity_core::isk::IskAmount;
use crate::wallets;
use infinity_service::{corporation, call::CallError};
use super::WalletEvents;

#[derive(Clone, Copy)]
pub struct FinancialOwner { pub id: i64, pub wallet_key: i32 }
impl FinancialOwner {
    pub fn cash(id: i64) -> Self { Self { id, wallet_key: ACCOUNT_CASH } }
}

pub fn actor_owner(me: i64, corp: i64, for_corp: bool, key: i32) -> FinancialOwner {
    if for_corp { FinancialOwner { id: corp, wallet_key: key } } else { FinancialOwner { id: me, wallet_key: ACCOUNT_CASH } }
}

pub async fn credit(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), owner: FinancialOwner, amount: IskAmount) -> Result<(), CallError> {
    if corporation::is_player_corp(owner.id) { wallets::corp_credit(ex, outbox, owner.id, owner.wallet_key, amount).await } else { wallets::credit(ex, outbox, owner.id, amount).await }
}
pub async fn debit(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), owner: FinancialOwner, amount: IskAmount) -> Result<(), CallError> {
    if corporation::is_player_corp(owner.id) { wallets::corp_debit(ex, outbox, owner.id, owner.wallet_key, amount).await } else { wallets::debit(ex, outbox, owner.id, amount).await }
}
