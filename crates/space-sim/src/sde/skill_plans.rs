//! Startup SQL adapter for certified plans and prerequisite graphs.
use crate::db::Db;
use infinity_sde::{skill_plans::SkillPlans, types::Types};
pub(super) async fn load(db: &Db, types: &Types) -> anyhow::Result<SkillPlans> {
    SkillPlans::from_rows(infinity_storage::dao::sde::skill_plans::load(db).await?, infinity_storage::dao::sde::skill_plans::requirements(db).await?, infinity_storage::dao::sde::skill_plans::careerpaths(db).await?, |id| types.get(id).is_some())
}
