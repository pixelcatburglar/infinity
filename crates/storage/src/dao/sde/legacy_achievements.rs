//! Startup-only native legacy achievement and statistic-name sources.
//! Mirrors the task tracker's static loader; no progress or game tables are read.
use crate::Executor;
use infinity_sde::rows::legacy_achievements::Row;

fn from_row(row: &tokio_postgres::Row) -> Row {
    Row { key: row.get("key"), data: row.get("data") }
}

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<(Vec<Row>, Vec<Row>), crate::Error> {
    let achievements = ex.query("SELECT key::text AS key, data::text AS data FROM sde_native.achievements ORDER BY key", &[]).await?;
    let events = ex.query("SELECT key::text AS key, data::text AS data FROM sde_native.achievementevents ORDER BY key", &[]).await?;
    Ok((achievements.iter().map(from_row).collect(), events.iter().map(from_row).collect()))
}
