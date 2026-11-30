//! Startup SQL adapter for the retail price snapshot.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::prices::Prices> {
    Ok(infinity_sde::prices::Prices::from_rows(infinity_storage::dao::sde::prices::load(db).await?))
}

#[cfg(all(test, feature = "tests-sde"))]
mod tests;
