//! Closed NPC bounty wallet/tax/journal posting for one captured source-system reward.
//! Actor ownership, security settlement and exact batch deletion remain with the payout coordinator.
use super::reward_tax::{self, LoyaltyRewards};
use crate::wallets::WalletEvents;
use infinity_service::{call::{db_err, CallError}, outbox::Notifications};
use infinity_storage::{Executor, dao::wallets::{accounts, journal}};
use infinity_core::{isk::IskAmount, consts::{ACCOUNT_CASH, OWNER_DED, REF_BOUNTY_PRIZES, REF_CORPORATION_TAX_NPC_BOUNTIES}};

pub async fn credit_in(tx: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + LoyaltyRewards + ?Sized), character: i64, system: i64, amount: IskAmount, now: i64) -> Result<(), CallError> {
    let settled = reward_tax::settle_reward(tx, outbox, character, amount, None).await?;
    let account = accounts::ensure(tx, character, ACCOUNT_CASH).await.map_err(db_err)?;
    journal::append(tx, account.id, settled.net, &journal::Entry {
        actor_id: character, entry_type_id: REF_BOUNTY_PRIZES,
        owner_id1: OWNER_DED, owner_id2: character,
        reference_id: system, created_at: now,
        description: "NPC bounty reward",
        market_transaction_id: None, order_id: None, side: 1,
    }).await.map_err(db_err)?;
    if let Some((corporation, tax_amount)) = settled.corporation {
        let corp_account = accounts::ensure(tx, corporation, ACCOUNT_CASH).await.map_err(db_err)?;
        journal::append(tx, corp_account.id, tax_amount, &journal::Entry {
            actor_id: character, entry_type_id: REF_CORPORATION_TAX_NPC_BOUNTIES,
            owner_id1: character, owner_id2: corporation,
            reference_id: system, created_at: now,
            description: "Corporation tax on NPC bounty",
            market_transaction_id: None, order_id: None, side: 1,
        }).await.map_err(db_err)?;
    }
    Ok(())
}
