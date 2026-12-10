//! Player bounty placement and read projections for bountySvc.
//! Uses bounty pools, contributions, wallet and durable notification tables.
//! Live kill-right visibility and actor coordination remain runtime-owned.
use infinity_storage::{Executor, dao::bounties as dao};
use infinity_service::{call::{db_err, notify_error, CallResult}, outbox::Notifications, values::keyval};
use crate::wallets::{self, WalletEvents};
use infinity_core::messages;
use marshal::Value;
/// Client appConst.py minimum player bounty.
pub const MIN_CHARACTER_BOUNTY: f64 = 1_000_000.0;
/// Client appConst.py minimum corporation bounty.
pub const MIN_CORPORATION_BOUNTY: f64 = 20_000_000.0;
/// Client appConst.py minimum alliance bounty.
pub const MIN_ALLIANCE_BOUNTY: f64 = 100_000_000.0;
/// Client appConst.py maximum bounty pool.
pub const MAX_BOUNTY: f64 = 100_000_000_000.0;
/// Server policy for leaderboard pages.
pub const TOP_LIST_PAGE: i64 = 50;
/// Server policy for search results on either side of the matching rank.
pub const SEARCH_CONTEXT: i64 = 5;

pub fn offset(page: i64) -> i64 { page.max(0).saturating_mul(TOP_LIST_PAGE) }

fn optional(id: Option<i64>) -> marshal::Value { id.map(marshal::Value::Int).unwrap_or(marshal::Value::None) }

/// `game.bounties.kind`: character owner.
pub const CHARACTER: i16 = 1;
/// `game.bounties.kind`: corporation owner.
pub const CORPORATION: i16 = 2;
/// `game.bounties.kind`: alliance owner.
pub const ALLIANCE: i16 = 3;
/// Client notificationconst bounty group and placement types.
const BOUNTY_GROUP: i32 = 10;
const PLACED_CHARACTER: i32 = 112;
const PLACED_CORPORATION: i32 = 113;
const PLACED_ALLIANCE: i32 = 114;
/// Client appConst.refBounty.
const REF_BOUNTY: i32 = 16;

pub fn row(b: &dao::Bounty) -> Value {
    keyval([("targetID", Value::Int(b.target_id)), ("bounty", Value::Float(b.amount)),
        ("corporationID", optional(b.corporation_id)), ("allianceID", optional(b.alliance_id))])
}
pub fn contribution(b: &dao::Contribution) -> Value {
    keyval([("contributionID", Value::Int(b.contribution_id)), ("targetID", Value::Int(b.target_id)),
        ("amount", Value::Float(b.amount)), ("corporationID", optional(b.corporation_id)), ("allianceID", optional(b.alliance_id))])
}
pub fn hunter(b: &dao::Hunter) -> Value {
    keyval([("bountyHunterID", Value::Int(b.bounty_hunter_id)), ("rowNumber", Value::Int(b.row_number)),
        ("corporationID", optional(b.corporation_id)), ("allianceID", optional(b.alliance_id)),
        ("bountiesClaimed", Value::Float(b.bounties_claimed)), ("numberOfKills", Value::Int(b.number_of_kills))])
}
pub fn valid_amount(kind: i16, amount: f64) -> bool {
    let minimum = match kind { CHARACTER => MIN_CHARACTER_BOUNTY, CORPORATION => MIN_CORPORATION_BOUNTY, ALLIANCE => MIN_ALLIANCE_BOUNTY, _ => return false };
    amount.is_finite() && (minimum..=MAX_BOUNTY).contains(&amount)
}

pub async fn add_in(
    db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized),
    me: i64, target: i64, amount: f64, now: i64,
) -> CallResult {
    // social::owners returns the supplied labels; these are schema kinds, not SDE type IDs.
    let owner = infinity_storage::dao::characters::social::owners(db, &[target], CHARACTER as i64, CORPORATION as i64, ALLIANCE as i64).await.map_err(db_err)?.pop().ok_or_else(|| notify_error(messages::bounty::UNKNOWN_OWNER))?;
    let kind = owner.type_id as i16;
    if !valid_amount(kind, amount) { return Err(notify_error(messages::bounty::INVALID_BOUNTY_AMOUNT)); }
    wallets::journal::debit(db, outbox, wallets::ownership::FinancialOwner::cash(me), infinity_core::isk::IskAmount::from_isk(amount)?, &infinity_storage::dao::wallets::journal::Entry {
        actor_id: me, entry_type_id: REF_BOUNTY, owner_id1: me, owner_id2: infinity_core::consts::OWNER_DED,
        reference_id: target, created_at: now, description: "Player bounty placement",
        market_transaction_id: None, order_id: None, side: 0,
    }).await?;
    if !dao::add(db, target, kind, amount, MAX_BOUNTY).await.map_err(db_err)? { return Err(notify_error(messages::bounty::INVALID_BOUNTY_AMOUNT)); }
    dao::contribute(db, target, me, amount, now).await.map_err(db_err)?;
    let type_id = match kind { CHARACTER => PLACED_CHARACTER, CORPORATION => PLACED_CORPORATION, _ => PLACED_ALLIANCE };
    let data = format!("{{bountyPlacerID: {me}, bounty: {amount}}}");
    for receiver in dao::members(db, target, kind).await.map_err(db_err)? {
        infinity_service::notifications::post(db, outbox, receiver, type_id, BOUNTY_GROUP, me, &data).await?;
    }
    let result = dao::get(db, &[target]).await.map_err(db_err)?;
    Ok(row(&result[0]))
}

pub fn pairs(rows: &[dao::Bounty]) -> Value {
    Value::list(rows.iter().map(|b| Value::tuple([Value::Int(b.target_id), row(b)])))
}

