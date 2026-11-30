//! Startup SQL adapter for enforceCriminalFlag components.
use crate::db::Db;
use infinity_sde::{crimewatch::Crimewatch, types::Types};
pub(super) async fn load(db: &Db, types: &Types) -> anyhow::Result<Crimewatch> {
    Crimewatch::from_rows(infinity_storage::dao::sde::crimewatch::load(db).await?, types)
}
