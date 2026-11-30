//! Startup loading of immutable faction rows from the faction DAO.
//! No direct client mirror; static indexing belongs to `infinity_sde`.
//! Dynamic faction state is not loaded here.

use {infinity_storage::dao, crate::db::Db};
use infinity_sde::factions::Factions;

pub(super) async fn load(db: &Db) -> anyhow::Result<Factions> {
    Ok(Factions::from_rows(dao::sde::factions::load(db).await?))
}
