//! Startup SQL adapter for immutable compression mappings.
use crate::db::Db;
use infinity_sde::{compression::Compression, types::Types};

pub(super) async fn load(db: &Db, types: &Types) -> anyhow::Result<Compression> {
    Compression::from_rows(infinity_storage::dao::sde::compression::load(db).await?, |id| types.get(id).is_some())
}
