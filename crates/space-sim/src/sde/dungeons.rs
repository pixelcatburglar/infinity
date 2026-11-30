//! Startup loading of native dungeon metadata for exploration and missions.
//! Client scan mirrors and map-derived indexes belong to `infinity_sde::dungeons`.
//! Live dungeon layouts are not loaded here.

use {infinity_storage::dao, crate::db::Db};
use infinity_sde::dungeons::Dungeons;

pub(super) async fn load(db: &Db) -> anyhow::Result<Dungeons> {
    Ok(Dungeons::from_rows(dao::sde::dungeons::load(db).await?))
}
