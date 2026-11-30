//! Startup read of native command-burst modifier collections.
//! Runtime buff state consumes these definitions through `sde::dbuff`; no
//! runtime or UI fields are projected here.
use crate::Executor;

use infinity_sde::rows::dbuff::Row;

fn from_row(row: &tokio_postgres::Row) -> Row {
    Row { key: row.get("key"), data: row.get("data") }
}

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<Row>, crate::Error> {
    let rows = ex.query("SELECT key, data::text AS data FROM sde_native.dbuffcollections ORDER BY key", &[]).await?;
    Ok(rows.iter().map(from_row).collect())
}
