//! Bounty placement and leaderboard mechanics backed by the bounty DAO.
//! The client contract is described by eve/client/script/ui/shared/bountySvc.py.
use super::*;
use infinity_core::messages;
use {infinity_storage::dao::bounties as dao, crate::db::outbox::{dispatch_world, Outbox}};
use infinity_core::time::filetime_now;
use infinity_service::call::{db_err, notify_error};
use infinity_economy::market;
use marshal::Value;

use infinity_economy::bounty::placement::{row, pairs, contribution, hunter};

pub(super) async fn add(c: &Client, target: i64, amount: f64) -> CallResult {
    if !amount.is_finite() { return Err(notify_error(messages::bounty::INVALID_BOUNTY_AMOUNT)); }
    let amount = market::round2(amount);
    let me = c.session.int("charid").unwrap_or(0);
    let _lock = market::lock().await;
    let now = filetime_now();
    c.db.transaction(|db, outbox: &mut Outbox| Box::pin(async move {
        infinity_economy::bounty::placement::add_in(db, outbox, me, target, amount, now).await
    }), |value, outbox| async move { dispatch_world(value, outbox, &c.world) }).await
}


pub(super) async fn get(c: &Client, ids: &[i64]) -> CallResult {
    Ok(pairs(&dao::get(&c.db, ids).await.map_err(db_err)?))
}
pub(super) async fn combined(c: &Client, ids: &[i64], targets: &[i64]) -> CallResult {
    let bounties = pairs(&dao::get(&c.db, ids).await.map_err(db_err)?);
    let rights = super::kill_rights::visible(c, targets).await?;
    Ok(Value::tuple([bounties, rights]))
}
pub(super) async fn mine(c: &Client) -> CallResult {
    let me = c.session.int("charid").unwrap_or(0);
    Ok(Value::list(dao::contributions(&c.db, me).await.map_err(db_err)?.iter().map(contribution)))
}
use infinity_economy::bounty::placement::offset;
pub(super) async fn top(c: &Client, kind: i16, page: i64) -> CallResult {
    let rows = dao::top(&c.db, kind, offset(page), TOP_LIST_PAGE).await.map_err(db_err)?;
    Ok(Value::tuple([Value::list(rows.iter().map(row)), Value::Int(filetime_now())]))
}
pub(super) async fn hunters(c: &Client, kind: i16, page: i64) -> CallResult {
    let rows = dao::hunters(&c.db, kind, offset(page), TOP_LIST_PAGE).await.map_err(db_err)?;
    Ok(Value::tuple([Value::list(rows.iter().map(hunter))]))
}
pub(super) async fn search(c: &Client, kind: i16, target: i64) -> CallResult {
    let rows = dao::search(&c.db, kind, target, SEARCH_CONTEXT).await.map_err(db_err)?;
    if rows.is_empty() { return Err(notify_error(messages::bounty::NO_BOUNTY)); }
    Ok(Value::list(rows.iter().map(|r| Value::tuple([Value::Int(r.rank), row(&r.bounty)]))))
}
