//! Client-to-runtime resource adapters; closed contract business lives in infinity-economy.
use super::*;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_economy::contracts::*;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_storage::dao::items::loading::ItemQuery;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_service::items::load_items;
#[cfg(all(test, feature = "tests-economy"))]
use infinity_core::consts::{ACCOUNT_CASH, FILETIME_DAY};
pub(super) async fn selected_owner(c: &Client, for_corp: bool) -> Result<Option<i64>, CallError> {
    infinity_economy::contracts::lists::selected_owner(&super::runtime::context(c), for_corp).await
}
pub(super) async fn counts(c: &Client) -> CallResult {
    infinity_economy::contracts::lists::counts(&super::runtime::context(c)).await
}
pub(super) async fn search(c: &Client, kw: &Value) -> CallResult {
    infinity_economy::contracts::lists::search(&super::runtime::context(c), kw).await
}
pub(super) async fn list_for_owner(c: &Client, call: &Call<'_>) -> CallResult {
    infinity_economy::contracts::lists::list_for_owner(&super::runtime::context(c), call).await
}
pub(super) async fn page_info(c: &Client) -> CallResult {
    infinity_economy::contracts::lists::page_info(&super::runtime::context(c)).await
}
pub(super) async fn login_info(c: &Client) -> CallResult {
    infinity_economy::contracts::lists::login_info(&super::runtime::context(c)).await
}
pub(super) async fn escrow(c: &Client) -> CallResult {
    infinity_economy::contracts::lists::escrow(&super::runtime::context(c)).await
}
pub(super) async fn items_in(c: &Client, station: i64, container: Option<i64>, for_corp: bool, flag: i32) -> CallResult {
    infinity_economy::contracts::lists::items_in(&super::runtime::context(c), station, container, for_corp, flag).await
}
pub(super) async fn container_counts(c: &Client, station: i64, ids: &[i64], for_corp: bool, flag: i32) -> CallResult {
    infinity_economy::contracts::lists::container_counts(&super::runtime::context(c), station, ids, for_corp, flag).await
}
pub(super) async fn split_stack(c: &Client, station_id: i64, item_id: i64, quantity: i64, for_corp: bool, flag: i32) -> CallResult {
    infinity_economy::contracts::lists::split_stack(&super::runtime::context(c), station_id, item_id, quantity, for_corp, flag).await
}
#[cfg(all(test, feature = "tests-economy"))] mod tests;
