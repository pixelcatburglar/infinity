//! Actual NPC and mission reward tax settlement in the caller's transaction.
//! Current corporation terms, journaled wallet credits and LP splits remain one shared business path.
//! Standings event mutation is supplied by the real upper outbox, not a duplicated schema.
use crate::wallets::{journal, ownership::FinancialOwner};
use infinity_storage::dao::wallets::journal::Entry;
use infinity_storage::{Executor, dao::corporations::tax as dao};
use infinity_service::{call::{db_err, CallError}, outbox::Notifications};
use crate::wallets::WalletEvents;
use std::future::Future;

pub trait LoyaltyRewards: Send {
    type Mutation: Clone + Send;
    fn add_lp(&mut self, ex: &(impl Executor + ?Sized), recipient: i64, issuer: i64, amount: i64, mutation: Self::Mutation) -> impl Future<Output = Result<(), CallError>> + Send;
    fn change_lp(&mut self, ex: &(impl Executor + ?Sized), owner: i64, issuer: i64, amount: i64, corporation: bool, mutation: Self::Mutation) -> impl Future<Output = Result<Option<i64>, CallError>> + Send;
}
/// Client appConst.minCorporationTaxAmount; server policy taxes only gross rewards strictly above it.
const MIN_CORPORATION_TAX_AMOUNT: f64 = 100_000.0;

pub struct LoyaltyReward<M> { pub issuer: i64, pub amount: i64, pub mutation: M }

/// The exact settled split of one reward: the net personal credit and the
/// corporation's actual positive tax, when one was credited.
pub struct RewardSettlement {
    pub net: infinity_core::isk::IskAmount,
    pub corporation: Option<(i64, infinity_core::isk::IskAmount)>,
}

/// Split one actual reward item using current corporation terms and the existing outbox.
/// The caller constructs the exact `gross_isk`; settlement preserves it and subtracts
/// the rounded tax in cents. The floating tax-rate policy itself is unchanged.
/// Positive corporate credits use the existing member-audience notification paths.
pub async fn settle_reward<O: Notifications + WalletEvents + LoyaltyRewards + ?Sized>(ex: &(impl Executor + ?Sized), outbox: &mut O, recipient: i64, gross_isk: infinity_core::isk::IskAmount, loyalty: Option<LoyaltyReward<O::Mutation>>, entry: &Entry<'_>, tax_entry_type: i32) -> Result<RewardSettlement, CallError> {
    let terms = dao::terms(ex, recipient).await.map_err(db_err)?.filter(|row| infinity_service::corporation::is_player_corp(row.corporation_id));
    if let Some(row) = &terms {
        if !row.isk_rate.is_finite() || !(0.0..=1.0).contains(&row.isk_rate) || !row.lp_rate.is_finite() || !(0.0..=1.0).contains(&row.lp_rate) {
            return Err(CallError::Internal(anyhow::anyhow!("invalid stored corporation tax rate")));
        }
    }
    let gross = gross_isk.wire_isk();
    let isk_tax = terms.as_ref().filter(|_| gross > MIN_CORPORATION_TAX_AMOUNT)
        .map_or(0.0, |row| crate::market::round2(gross * row.isk_rate));
    let exact_tax = infinity_core::isk::IskAmount::from_isk(isk_tax)?;
    let net = gross_isk.checked_sub(exact_tax).ok_or(infinity_core::isk::AmountError)?;
    let description = terms.as_ref().filter(|_| !exact_tax.is_zero())
        .map(|row| format!("{{{tax_entry_type}: [{}, {}]}}", row.corporation_id, exact_tax.decimal()));
    let personal_entry = Entry { description: description.as_deref().unwrap_or(entry.description), ..*entry };
    if !gross_isk.is_zero() {
        journal::credit_reward(ex, outbox, FinancialOwner::cash(recipient), net, &personal_entry).await?;
    }
    let mut corporation = None;
    if let Some(row) = terms.as_ref().filter(|_| isk_tax > 0.0) {
        journal::credit(ex, outbox, FinancialOwner::cash(row.corporation_id), exact_tax, &Entry {
            actor_id: entry.actor_id, entry_type_id: tax_entry_type,
            owner_id1: recipient, owner_id2: row.corporation_id,
            reference_id: entry.reference_id, created_at: entry.created_at,
            description: "Corporation reward tax",
            market_transaction_id: None, order_id: None, side: 1,
        }).await?;
        corporation = Some((row.corporation_id, exact_tax));
    }
    if let Some(loyalty) = loyalty {
        let lp_tax = match terms.as_ref() {
            Some(row) if loyalty.amount > 0 && loyalty.issuer != 0 && row.lp_rate > 0.0 => dao::loyalty_tax(ex, loyalty.amount, row.lp_rate).await.map_err(db_err)?,
            _ => 0,
        };
        let corporate_mutation = (lp_tax > 0).then(|| loyalty.mutation.clone());
        outbox.add_lp(ex, recipient, loyalty.issuer, loyalty.amount - lp_tax, loyalty.mutation).await?;
        if let (Some(row), Some(mutation)) = (terms.as_ref(), corporate_mutation) {
            outbox.change_lp(ex, row.corporation_id, loyalty.issuer, lp_tax, true, mutation).await?;
        }
    }
    Ok(RewardSettlement { net, corporation })
}

