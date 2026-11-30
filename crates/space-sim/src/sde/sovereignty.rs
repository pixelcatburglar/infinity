//! Startup-only Sovereignty Hub row loading; static validation lives in infinity_sde.
use {infinity_storage::dao::sde::space_components as dao, crate::db::Db};
use infinity_core::consts::TYPE_SOVEREIGNTY_HUB;
use infinity_sde::{sovereignty::Sovereignty, types::Types};

pub(crate) async fn load(db: &Db, types: &Types) -> anyhow::Result<Sovereignty> {
    Sovereignty::from_rows(dao::load(db, TYPE_SOVEREIGNTY_HUB).await?, types.get(TYPE_SOVEREIGNTY_HUB).map(|t| t.group_id))
}

