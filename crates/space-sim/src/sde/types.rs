//! Startup SQL orchestration for inventory types; synthetic server fixtures use the same row constructor.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::types::Types> {
    let (types, groups, categories, attrs, effects, materials, names) = tokio::try_join!(
        infinity_storage::dao::sde::types::types(db), infinity_storage::dao::sde::types::groups(db),
        infinity_storage::dao::sde::types::categories(db), infinity_storage::dao::sde::types::attributes(db),
        infinity_storage::dao::sde::types::effects(db), infinity_storage::dao::sde::types::materials(db),
        infinity_storage::dao::sde::localization::type_names(db),
    )?;
    Ok(infinity_sde::types::Types::from_rows(types, groups, categories, attrs, effects, materials).with_names(names))
}
