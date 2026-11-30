//! Startup SQL adapter for the operator-provided LP offer catalogue.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::lp_offers::LpOffers> {
    infinity_sde::lp_offers::LpOffers::from_rows(infinity_storage::dao::sde::lp_offers::load(db).await?)
}
