//! Paid daily completion settlement after pending native deliveries are drained.
//! Uses canonical LP authority and immutable prepared daily changes in the caller's transaction.
use infinity_core::consts::CORP_HERALDRY;
use infinity_storage::{Executor, transaction::TransactionError, dao::{accounts::subscriptions, daily_goals::{instances, receipts::{self, PaymentRow}}}};
use infinity_service::{subscriptions as rules, facts::{FactContext, FactOrigin, LoyaltyReason}};
use crate::standings::{self, LoyaltyEvents, LoyaltyMutation};
use super::{Error, progress::{self, Effects, prepare::PreparedChange}};

/// `get_remaining_completion_convenience_num` in completion_convenience/util.py.
const DAILY_COMPLETION_LIMIT: u64 = 2;
/// `PRICE_FIRST_COMPLETION` in dailygoals/client/const.py.
const FIRST_PRICE: i64 = 2500;
/// `PRICE_SECOND_COMPLETION` in dailygoals/client/const.py.
const SECOND_PRICE: i64 = 4500;
fn remaining(bonus: u64, paid: u64) -> u64 { DAILY_COMPLETION_LIMIT.saturating_sub(bonus.max(paid)) }
fn price(paid: u64) -> Option<i64> { match paid { 0 => Some(FIRST_PRICE), 1 => Some(SECOND_PRICE), _ => None } }

#[derive(Debug)]
pub enum TxError { Stale, Domain(Error) }
impl From<infinity_storage::Error> for TxError { fn from(e: infinity_storage::Error) -> Self { Self::Domain(e.into()) } }
impl From<Error> for TxError { fn from(e: Error) -> Self { Self::Domain(e) } }
impl From<progress::ApplyError> for TxError { fn from(e: progress::ApplyError) -> Self { match e { progress::ApplyError::Reprepare => Self::Stale, progress::ApplyError::Domain(e) => Self::Domain(e) } } }
impl TransactionError for TxError { fn is_retryable_transaction(&self) -> bool { match self { Self::Stale => false, Self::Domain(e) => e.is_retryable_transaction() } } }
#[derive(Clone, Copy)]
pub enum Outcome { Paid, Natural }

pub async fn settle<P>(tx: &(impl Executor + ?Sized), outbox: &mut (impl Effects + LoyaltyEvents), user: i64, owner: i64, id: &str, target: &instances::GoalRow, bonus_id: &str, bonus_progress: u64, omega_required: bool, change: Option<&PreparedChange<P>>, at: i64) -> Result<Outcome, TxError> {
    let actual = instances::get(tx, owner, id).await?.ok_or(Error::Missing)?;
    if &actual != target { return Err(TxError::Stale); }
    let bonus = instances::get(tx, owner, bonus_id).await?.ok_or(Error::Unavailable)?;
    if bonus.progress != bonus_progress { return Err(TxError::Stale); }
    if receipts::payment(tx, owner, id).await?.is_some() { return Err(TxError::Stale); }
    if actual.completed_at.is_some() { return Ok(Outcome::Natural); }
    let now = infinity_core::time::filetime_now();
    if now < actual.period_start || now >= actual.period_end || actual.voided_at.is_some() { return Err(Error::Forbidden.into()); }
    let grade = subscriptions::lock(tx, user).await?;
    if omega_required && !actual.earned_omega && rules::effective_grade(&grade, now) != rules::OMEGA { return Err(Error::Forbidden.into()); }
    let paid = u64::try_from(receipts::payment_count(tx, owner, actual.period_start).await?).map_err(|_| Error::Invalid)?;
    if remaining(bonus.progress, paid) == 0 { return Err(Error::Forbidden.into()); }
    let amount = price(paid).ok_or(Error::Forbidden)?;
    let mutation = LoyaltyMutation { reason: LoyaltyReason::DailyCompletion, occurred_at: at, context: FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: None, station_id: None, origin: FactOrigin::Natural } };
    standings::add_lp(tx, outbox, owner, CORP_HERALDRY, -amount, mutation).await.map_err(Error::from)?;
    let receipt = PaymentRow { goal_id: id.to_owned(), character_id: owner, day_start: actual.period_start, ordinal: i16::try_from(paid + 1).map_err(|_| Error::Invalid)?, issuer_id: CORP_HERALDRY, amount, paid_at: at };
    if !receipts::insert_payment(tx, &receipt).await? { return Err(TxError::Stale); }
    let change = change.ok_or(Error::Unavailable)?;
    change.prelock(tx).await?;
    change.apply(tx, outbox).await?;
    Ok(Outcome::Paid)
}
#[cfg(test)] mod tests;

/// Successful original payment receipts precede all present-day admission checks.
pub async fn replay(ex: &(impl Executor + ?Sized), owner: i64, id: &str) -> Result<bool, Error> {
    Ok(receipts::payment(ex, owner, id).await?.is_some())
}
