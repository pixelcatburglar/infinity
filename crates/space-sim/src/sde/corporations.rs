//! Startup loading of NPC corporation rows from the corporation DAO.
//! No direct client mirror; static queries belong to `infinity_sde`.
//! Dynamic member counts are not loaded here.

use {infinity_storage::dao, crate::db::Db};
use infinity_sde::corporations::NpcCorporations;

pub(super) async fn load(db: &Db) -> anyhow::Result<NpcCorporations> {
    Ok(NpcCorporations::from_rows(dao::sde::corporations::load(db).await?))
}
