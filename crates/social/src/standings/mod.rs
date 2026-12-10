//! Closed standing authority and loyalty mutations over game.standings and game.lp_balances.
//! Mirrors standingsvc and loyaltyPointStore; runtime event delivery remains caller-owned.
use infinity_service::{call::{db_err, notify_error, CallError}, facts::{FactContext, FactOrigin}, outbox::Notifications};
use infinity_storage::Executor;
use infinity_core::messages;
use infinity_service::facts::LoyaltyReason;

pub mod mutation;
pub mod bonuses;
pub mod lp_store_mgr;
pub mod loyalty;
pub mod gm;
pub mod standing_mgr;
pub mod lp_svc;
pub mod policy;
mod corporation;

/// Client standings convention: absolute standing limit.
pub const STANDING_LIMIT: f64 = 10.0;
/// Client standingsvc agent access: required standing for levels 2 through 5.
const AGENT_LEVEL_STANDINGS: [f64; 4] = [1.0, 3.0, 5.0, 7.0];
/// Client standingsvc agent access: level two.
const AGENT_LEVEL_TWO: i64 = 2;
/// Client standingsvc agent access: level three.
const AGENT_LEVEL_THREE: i64 = 3;
/// Client standingsvc agent access: level four.
const AGENT_LEVEL_FOUR: i64 = 4;

/// The effective standing an agent of `level` asks for.
pub fn required_for_level(level: i64) -> f64 {
    match level {
        ..=1 => f64::NEG_INFINITY,
        AGENT_LEVEL_TWO => AGENT_LEVEL_STANDINGS[0],
        AGENT_LEVEL_THREE => AGENT_LEVEL_STANDINGS[1],
        AGENT_LEVEL_FOUR => AGENT_LEVEL_STANDINGS[2],
        _ => AGENT_LEVEL_STANDINGS[3],
    }
}

/// Enqueue the existing earning fact in the caller's real transaction outbox.
pub trait LoyaltyEvents: Notifications {
    fn loyalty_points_earned(&mut self, char_id: i64, issuer_id: i64, amount: i64, reason: LoyaltyReason, occurred_at: i64, context: FactContext);
}

pub async fn lp_balance(db: &(impl Executor + ?Sized), char_id: i64, corp: i64) -> Result<i64, CallError> {
    Ok(infinity_storage::dao::wallets::loyalty::balance(db, char_id, corp).await.map_err(db_err)?.unwrap_or(0))
}

/// Positive loyalty balances held by a character.
pub async fn lp_balances(db: &(impl Executor + ?Sized), char_id: i64) -> Result<Vec<(i64, i64)>, CallError> {
    Ok(infinity_storage::dao::wallets::loyalty::list(db, char_id).await.map_err(db_err)?
        .into_iter().map(|row| (row.corp_id, row.amount)).collect())
}

#[derive(Clone)]
pub struct LoyaltyMutation {
    pub reason: LoyaltyReason,
    pub context: FactContext,
    pub occurred_at: i64,
}

/// Change an owner's LP and queue the appropriate post-commit notification.
/// Zero amount or missing issuer is a no-op; only natural character mission LP earns a fact.
pub async fn change_lp(db: &(impl Executor + ?Sized), outbox: &mut (impl LoyaltyEvents + ?Sized), owner: i64, issuer: i64, amount: i64, corporation: bool, mut mutation: LoyaltyMutation) -> Result<Option<i64>, CallError> {
    if amount == 0 || issuer == 0 { return Ok(None); }
    let Some(after) = infinity_storage::dao::wallets::loyalty::add(db, owner, issuer, amount).await.map_err(db_err)? else {
        let before = lp_balance(db, owner, issuer).await?;
        return Err(notify_error(&messages::loyalty_balance_message(before)));
    };
    if !corporation && amount > 0 && issuer != infinity_core::consts::CORP_HERALDRY && mutation.reason == LoyaltyReason::MissionReward && mutation.context.origin == FactOrigin::Natural {
        let org = infinity_storage::dao::characters::members::organization(db, owner).await.map_err(db_err)?;
        mutation.context.corporation_id = org.as_ref().map(|o| o.corporation_id);
        mutation.context.alliance_id = org.and_then(|o| o.alliance_id);
        if let Some(ship) = mutation.context.ship_id {
            mutation.context.ship_type_id = infinity_storage::dao::items::loading::load_items(db, infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.map_err(db_err)?.first().map(|item| item.type_id);
        }
        outbox.loyalty_points_earned(owner, issuer, amount, mutation.reason, mutation.occurred_at, mutation.context);
    }
    loyalty::notify_change(db, outbox, owner, issuer, after - amount, after, corporation).await?;
    Ok(Some(after))
}

/// Add or take character loyalty points in the caller's transaction.
pub async fn add_lp(db: &(impl Executor + ?Sized), outbox: &mut (impl LoyaltyEvents + ?Sized), char_id: i64, corp: i64, amount: i64, mutation: LoyaltyMutation) -> Result<(), CallError> {
    change_lp(db, outbox, char_id, corp, amount, false, mutation).await.map(|_| ())
}
