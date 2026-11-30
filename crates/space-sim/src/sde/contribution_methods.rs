//! Startup SQL adapter for native contribution methods.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::contribution_methods::ContributionMethods> {
    infinity_sde::contribution_methods::ContributionMethods::from_rows(infinity_storage::dao::sde::contribution_methods::load(db).await?)
}
