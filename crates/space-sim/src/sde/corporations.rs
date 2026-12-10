//! Startup loading of NPC corporation rows from the corporation DAO.
//! No direct client mirror; static queries belong to `infinity_sde`.
//! Dynamic member counts are not loaded here.

use {infinity_storage::dao, crate::db::Db};
use infinity_sde::corporations::NpcCorporations;

pub(super) async fn load(db: &Db) -> anyhow::Result<NpcCorporations> {
    let (rows, names) = tokio::try_join!(dao::sde::corporations::load(db), dao::sde::localization::corporation_names(db))?;
    Ok(NpcCorporations::from_rows(rows).with_names(names))
}
