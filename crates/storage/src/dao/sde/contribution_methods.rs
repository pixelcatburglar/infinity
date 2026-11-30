//! Startup read of native contribution-method metadata.
//! Client goal configuration consumes these definitions; runtime progress is not handled here.
use crate::Executor;

use infinity_sde::rows::contribution_methods::Row;

fn from_row(row: &tokio_postgres::Row) -> Row {
    Row { key: row.get("key"), data: row.get("data") }
}

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<Row>, crate::Error> {
    let rows = ex.query("SELECT key, data::text AS data FROM sde_native.contributionmethods", &[]).await?;
    Ok(rows.iter().map(from_row).collect())
}
