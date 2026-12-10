//! Startup unbinding rules for soulBound/fsd/ItemUnbindConfig.py.
//! Loads native configuration once; runtime binding and consumption are caller-owned.
use crate::db::Db;
use infinity_sde::{soul_bound::SoulBound, types::Types};

pub(super) async fn load(db: &Db, types: &Types) -> anyhow::Result<SoulBound> {
    SoulBound::from_rows(infinity_storage::dao::sde::soul_bound::load(db).await?, |id| types.get(id).is_some())
}
