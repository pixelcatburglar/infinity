//! Startup SQL adapter for the requested static type lists.
use crate::db::Db;
use infinity_sde::{space_components::SpaceComponents, typelists::TypeLists, types::Types};
pub(super) async fn load(db: &Db, types: &Types, components: &SpaceComponents) -> anyhow::Result<TypeLists> {
    let mut ids = TypeLists::requested_ids(types)?;
    ids.extend(components.link_type_lists());
    let keys: Vec<String> = ids.iter().map(ToString::to_string).collect();
    TypeLists::from_rows(&ids, infinity_storage::dao::sde::typelists::load(db, &keys).await?)
}
