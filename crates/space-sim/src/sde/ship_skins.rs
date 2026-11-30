//! Startup SQL adapter for first-party SKIN definitions.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::ship_skins::ShipSkins> {
    let (skins, licenses) = tokio::try_join!(infinity_storage::dao::sde::ship_skins::skins(db), infinity_storage::dao::sde::ship_skins::licenses(db))?;
    Ok(infinity_sde::ship_skins::ShipSkins::from_rows(skins, licenses))
}

#[cfg(all(test, feature = "tests-sde"))]
mod tests;
