//! Concurrent startup loading of typed industry blueprint and station services.
//! Client `industry` mirrors and indexing belong to `infinity_sde::industry`.
//! Unsupported activities and native tables are not loaded here.

use {infinity_storage::dao::sde::industry as dao, crate::db::Db};
use infinity_sde::industry::Industry;

pub(super) async fn load(db: &Db) -> anyhow::Result<Industry> {
    let (heads, parts, operations) = tokio::try_join!(dao::activities(db), dao::parts(db), dao::operations(db))?;
    Ok(Industry::from_rows(heads, parts, operations))
}
