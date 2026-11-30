//! Targeted startup read of `sde_native.spacecomponentsbytype`.
//! Client deploy, decay and entosis component consumers read the corresponding definitions;
//! validation is performed by the immutable SDE projection, not this DAO.
//! Other component types and runtime state are not loaded here.
use crate::Executor;

use infinity_sde::rows::space_components::ComponentRow;

fn component_row(row: &tokio_postgres::Row) -> ComponentRow {
    ComponentRow { key: row.get("key"), data: row.get("data") }
}

pub async fn load(ex: &(impl Executor + ?Sized), type_id: i32) -> Result<Vec<ComponentRow>, crate::Error> {
    let key = type_id.to_string();
    let rows = ex.query("SELECT key, data::text AS data FROM sde_native.spacecomponentsbytype WHERE key = $1", &[&key]).await?;
    Ok(rows.iter().map(component_row).collect())
}
