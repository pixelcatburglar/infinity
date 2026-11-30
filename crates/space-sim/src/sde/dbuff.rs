//! Startup SQL and authored-binding adapter for native modifier collections.
use crate::db::Db;
/// Authored bytes are passed unchanged into the lower parser and retained by the model.
pub(crate) const BINDING_BYTES: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/content/industrial_invulnerability_bindings.json"));
pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::dbuff::Dbuffs> {
    infinity_sde::dbuff::Dbuffs::from_rows(infinity_storage::dao::sde::dbuff::load(db).await?, BINDING_BYTES)
}
#[cfg(all(test, feature = "tests-sde"))]
mod tests;
#[cfg(all(test, feature = "tests-sde"))]
mod server_bindings;
#[cfg(all(test, any(feature = "tests-space", feature = "tests-lua")))]
#[path = "dbuff/tests/fixture.rs"]
pub(crate) mod fixture;
