//! Startup SQL adapter for native station graphic locations.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::graphic_locations::GraphicLocations> {
    infinity_sde::graphic_locations::GraphicLocations::from_rows(infinity_storage::dao::sde::graphic_locations::load(db).await?)
}
#[cfg(all(test, feature = "tests-sde"))]
mod tests;
