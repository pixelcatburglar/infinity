//! Startup-only Hub and command-node component loading; validation lives in infinity_sde.
use {infinity_storage::dao::sde::space_components as dao, crate::db::Db};
use infinity_core::consts::TYPE_SOVEREIGNTY_HUB;
use infinity_core::consts::sovereignty::TYPE_SOVEREIGNTY_COMMAND_NODE;
use infinity_sde::{sovereignty::Sovereignty, types::Types};

pub(crate) async fn load(db: &Db, types: &Types) -> anyhow::Result<Sovereignty> {
    Sovereignty::from_rows(dao::load(db, TYPE_SOVEREIGNTY_HUB).await?, types.get(TYPE_SOVEREIGNTY_HUB).map(|t| t.group_id))?
        .with_command_node(dao::load(db, TYPE_SOVEREIGNTY_COMMAND_NODE).await?, types.get(TYPE_SOVEREIGNTY_COMMAND_NODE).map(|t| t.group_id))
}

