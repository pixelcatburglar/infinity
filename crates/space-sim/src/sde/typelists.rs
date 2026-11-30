//! Startup SQL adapter for the requested static type lists.
use crate::db::Db;
use infinity_sde::{typelists::TypeLists, types::Types};
pub(super) async fn load(db: &Db, types: &Types) -> anyhow::Result<TypeLists> {
    let ids = TypeLists::requested_ids(types)?;
    let keys: Vec<String> = ids.iter().map(ToString::to_string).collect();
    TypeLists::from_rows(&ids, infinity_storage::dao::sde::typelists::load(db, &keys).await?)
}
