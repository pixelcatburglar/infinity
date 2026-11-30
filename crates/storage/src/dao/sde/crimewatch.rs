//! Startup read of `sde_native.spacecomponentsbytype` for crimewatch.
//!
//! Only rows that contain an `enforceCriminalFlag` object are returned. The
//! projection validates the two flags the client reads; this query does not
//! interpret a missing component or invent a flag. Other component classes
//! stay with their own loaders.

use crate::Executor;

use infinity_sde::rows::crimewatch::ComponentRow;

fn from_row(row: &tokio_postgres::Row) -> ComponentRow {
    ComponentRow { key: row.get("key"), data: row.get("data") }
}

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<ComponentRow>, crate::Error> {
    let rows = ex.query(
        "SELECT key, data::text AS data FROM sde_native.spacecomponentsbytype WHERE data ? 'enforceCriminalFlag'",
        &[],
    ).await?;
    Ok(rows.iter().map(from_row).collect())
}
