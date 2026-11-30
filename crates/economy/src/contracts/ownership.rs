//! Financial owners and corporate authority for contractProxy, mirroring
//! `eve/client/script/ui/shared/neocom/contracts/contracts.py` and contract details.
//! Uses `game.contracts`, `game.characters` and `game.corp_wallets` through shared APIs.
//! Corporate actions require contract-manager authority and access to the selected wallet;
//! corporate notifications go to active members. Contract-specific journals are not kept.

use infinity_core::consts::{ACCOUNT_CASH, ROLE_CONTRACT_MANAGER};
use infinity_storage::dao::{characters::members, contracts::Contract};
use infinity_storage::Executor;
use infinity_service::{outbox::Notifications, corporation};
use infinity_core::messages;
use crate::corpwallet;
use infinity_service::call::{db_err, notify_error, CallError};
use crate::wallets::ownership::{actor_owner, FinancialOwner};
use marshal::Value;

pub fn issuer_owner(contract: &Contract) -> FinancialOwner {
    actor_owner(contract.issuer, contract.issuer_corp, contract.for_corp, contract.issuer_wallet_key)
}
pub fn acceptor_owner(contract: &Contract) -> FinancialOwner {
    FinancialOwner { id: contract.acceptor, wallet_key: if corporation::is_player_corp(contract.acceptor) { contract.acceptor_wallet_key } else { ACCOUNT_CASH } }
}

pub async fn authorize_corporate_action(ex: &(impl Executor + ?Sized), actor: i64, corp: i64, wallet_key: i32) -> Result<(), CallError> {
    if !corporation::is_player_corp(corp) || !infinity_storage::dao::corporations::registry::lock_admission(ex, &[], &[corp], &[actor]).await.map_err(db_err)? {
        return Err(notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED));
    }
    let allowed = corporation::load(ex, actor).await?.is_some_and(|authority|
        corporation::allows(&authority, corp, ROLE_CONTRACT_MANAGER) && corpwallet::can_take(&authority, corp, wallet_key));
    if !allowed { return Err(notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED)); }
    Ok(())
}

pub async fn tell(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), owner_id: i64, event: &str, contract_id: i64) -> Result<(), CallError> {
    if corporation::is_player_corp(owner_id) {
        for id in members::active_ids(ex, owner_id).await.map_err(db_err)? { outbox.notify_pilot(id, event, vec![Value::Int(contract_id)]); }
    } else if owner_id != 0 {
        outbox.notify_pilot(owner_id, event, vec![Value::Int(contract_id)]);
    }
    Ok(())
}
