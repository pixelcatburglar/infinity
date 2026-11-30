//! Startup SQL adapter for native wreck mappings.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::wrecks::Wrecks> {
    let rows = infinity_storage::dao::sde::wrecks::load(db).await?;
    let by_type = infinity_storage::dao::sde::wrecks::type_wrecks(db).await?;
    infinity_sde::wrecks::Wrecks::from_rows(rows, by_type)
}
