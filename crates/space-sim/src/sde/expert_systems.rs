//! Startup SQL adapter for native expert-system definitions.
use crate::db::Db;
use infinity_sde::{expert_systems::ExpertSystems, types::Types};
pub(super) async fn load(db: &Db, types: &Types) -> anyhow::Result<ExpertSystems> {
    ExpertSystems::from_rows(infinity_storage::dao::sde::expert_systems::load(db).await?, |id| types.get(id).and_then(|ty| ty.category_id))
}
