//! Shared inaccessible item custody for trades and asynchronous project deliveries.
//! Uses game.items ancestry, game.trades and game.freelance_project_deliveries.
//! Callers own row locks and transactions; this query grants no movement authority.
use crate::{Error, Executor};

struct Reserved { origin: i64 }
impl Reserved {
    fn from_row(row: &tokio_postgres::Row) -> Self { Self { origin: row.get("origin") } }
}

/// Return supplied IDs inside live custody, including the synthetic container IDs.
/// UNION terminates malformed ancestry cycles without exposing their contents.
pub async fn reserved(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<Vec<i64>, Error> {
    if ids.is_empty() { return Ok(Vec::new()); }
    let rows = ex.query(
        "WITH RECURSIVE ancestors(origin, id) AS (
             SELECT id, id FROM unnest($1::bigint[]) AS ids(id)
             UNION SELECT a.origin, i.location_id FROM ancestors a JOIN game.items i ON i.item_id = a.id
         ) SELECT DISTINCT a.origin FROM ancestors a
         WHERE EXISTS (SELECT 1 FROM game.trades t WHERE t.trade_id = a.id AND t.state = 'open')
            OR EXISTS (SELECT 1 FROM game.freelance_project_deliveries d WHERE d.status = 'escrowed'
                       AND (d.escrow_location = a.id OR d.escrow_item_id = a.id))
         ORDER BY a.origin", &[&ids],
    ).await?;
    Ok(rows.iter().map(|row| Reserved::from_row(row).origin).collect())
}
