//! Startup-only repairable-ship row loading; validation and repair queries live in infinity_sde.
use {infinity_storage::dao::sde::repairable_ship as dao, crate::db::Db};
use infinity_sde::{compression::Compression, industry::Industry, repairable_ship::RepairableShip, types::Types};

pub(crate) async fn load(db: &Db, types: &Types, industry: &Industry, compression: &Compression) -> anyhow::Result<RepairableShip> {
    let (types_rows, component_rows, unrepairable_rows, variation_rows, randomized_rows, catalogue_rows) = tokio::try_join!(
        dao::repairable_types(db), dao::refurbished_components(db), dao::unrepairable_items(db),
        dao::variations(db), dao::randomized_materials(db), dao::catalogue(db),
    )?;
    RepairableShip::from_rows(types_rows, component_rows, unrepairable_rows, variation_rows, randomized_rows, catalogue_rows,
        types, industry, compression)
}

