//! Targeted startup space-component reads; immutable parsing lives in infinity_sde.
use {infinity_storage::dao::sde::space_components as dao, crate::db::Db};
use infinity_sde::{space_components::{ComponentDefinition, SpaceComponents}, types::Types};

pub(crate) async fn load(db: &Db, types: &Types) -> anyhow::Result<SpaceComponents> {
    let mut components = SpaceComponents::default();
    for ty in SpaceComponents::component_types(types) {
        let type_id = ty.type_id;
        let rows = dao::load(db, type_id).await?;
        components.insert_definition(type_id, ComponentDefinition::from_rows(rows, ty)?);
    }
    Ok(components)
}
