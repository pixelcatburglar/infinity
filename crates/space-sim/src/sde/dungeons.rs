//! Startup loading of native dungeon metadata and archetype title IDs.
//! Client scan/editor mirrors and map-derived indexes belong to `infinity_sde::dungeons`.
//! Reads narrow `sde_native.dungeons` and `archetypes` projections once; live layouts
//! and editor mutations are not loaded here.

use {infinity_storage::dao, crate::db::Db};
use infinity_sde::dungeons::Dungeons;

pub(super) async fn load(db: &Db) -> anyhow::Result<Dungeons> {
    let rows = dao::sde::dungeons::load(db).await?;
    let titles = dao::sde::dungeons::archetype_titles(db).await?;
    Ok(Dungeons::from_rows(rows).with_archetype_titles(titles))
}
