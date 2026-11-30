//! Startup SQL and authored-price adapter for the New Eden Store.
use crate::db::Db;
use infinity_sde::{store::Store, expert_systems::ExpertSystems, types::Types};
pub(super) async fn load(db: &Db, types: &Types, experts: &ExpertSystems) -> anyhow::Result<Store> {
    let expert_offers = infinity_sde::store::expert_systems::parse(include_str!("../../content/expert_system_store.json"), |id| types.get(id).is_some(), |id| experts.get(id).is_some())?;
    let (presentation, icons, groups, campaigns) = tokio::try_join!(infinity_storage::dao::sde::store::presentation(db), infinity_storage::dao::sde::store::icons(db), infinity_storage::dao::sde::store::groups(db), infinity_storage::dao::sde::store::campaigns(db))?;
    Ok(Store::from_rows(presentation, icons, groups, campaigns, expert_offers))
}
#[cfg(all(test, feature = "tests-sde"))]
mod tests;
