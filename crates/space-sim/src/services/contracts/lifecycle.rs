//! Client-to-runtime resource adapters; closed contract business lives in infinity-economy.
use super::*;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_economy::contracts::*;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_storage::dao::{contracts::shared, items::{loading::ItemQuery, transfers}};
#[cfg(all(test, feature = "tests-economy"))]
use infinity_service::items::load_items;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_core::consts::{ACCOUNT_CASH, TYPE_PLASTIC_WRAP};
#[cfg(all(test, feature = "tests-economy"))]
use infinity_economy::contracts::lifecycle::volume;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_economy::wallets::ownership as wallet_ownership;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_core::isk::IskAmount;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_storage::dao::contracts::lifecycle as contract_dao;
#[cfg(all(test, feature = "tests-economy"))]
use crate::db::outbox::{dispatch_world, Outbox};
pub(super) async fn create(c: &Client, info: &Value) -> CallResult {
    infinity_economy::contracts::lifecycle::create(&super::runtime::context(c), info).await
}
pub(super) async fn accept(c: &Client, id: i64, for_corp: bool) -> CallResult {
    infinity_economy::contracts::lifecycle::accept(&super::runtime::context(c), id, for_corp).await
}
pub(super) async fn complete(c: &Client, id: i64, status: i32) -> CallResult {
    infinity_economy::contracts::lifecycle::complete(&super::runtime::context(c), id, status).await
}
pub(super) async fn delete_one(c: &Client, id: i64) -> Result<(), CallError> {
    infinity_economy::contracts::lifecycle::delete_one(&super::runtime::context(c), id).await
}
pub(super) async fn place_bid(c: &Client, id: i64, amount: f64, for_corp: bool) -> CallResult {
    infinity_economy::contracts::lifecycle::place_bid(&super::runtime::context(c), id, amount, for_corp).await
}
pub(super) async fn gm_expire(c: &Client, id: i64) -> CallResult {
    infinity_economy::contracts::lifecycle::gm_expire(&super::runtime::context(c), id).await
}
pub(super) async fn settle_expired(db: &Db, sde: &Arc<Sde>, world: &World) -> Result<(), CallError> {
    infinity_economy::contracts::lifecycle::settle_expired(db, sde, world).await
}
#[cfg(all(test, feature = "tests-economy"))] mod tests;
