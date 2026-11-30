//! Startup SQL orchestration for immutable dogma metadata.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::dogma::Dogma> {
    let (attributes, effects, modifiers) = tokio::try_join!(infinity_storage::dao::sde::dogma::attributes(db), infinity_storage::dao::sde::dogma::effects(db), infinity_storage::dao::sde::dogma::modifiers(db))?;
    Ok(infinity_sde::dogma::Dogma::from_rows(attributes, effects, modifiers))
}
