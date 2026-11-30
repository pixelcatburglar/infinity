//! Startup SQL adapter for corporation role definitions.
use crate::db::Db;
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::corporation_roles::CorporationRoles> {
    let (roles, groups) = tokio::try_join!(infinity_storage::dao::sde::corporation_roles::roles(db), infinity_storage::dao::sde::corporation_roles::groups(db))?;
    infinity_sde::corporation_roles::CorporationRoles::from_rows(roles, groups)
}
