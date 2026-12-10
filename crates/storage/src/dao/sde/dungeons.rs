//! Startup projections of dungeon metadata for exploration and missions.
//! Clients consume generated sites via `eve/client/script/parklife/scanSvc.py:253-260`
//! and browse metadata via `eve/client/script/ui/inflight/dungeoneditor.py`.
//! Sources are `sde_native.dungeons` and `archetypes`; dungeon layouts and whole
//! JSON objects are not loaded.

use crate::Executor;
use infinity_sde::dungeons::Dungeon;
use tokio_postgres::Row;

fn from_row(row: &Row) -> Dungeon {
    Dungeon { id: row.get("id"), name_id: row.get("name_id"), has_name: row.get("has_name"),
        difficulty: row.get("difficulty"), faction_id: row.get("faction_id"),
        archetype: row.get("archetype"), gated: row.get("gated") }
}
pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<Dungeon>, crate::Error> {
    Ok(ex.query("SELECT key::bigint AS id, (data->>'dungeonNameID')::bigint AS name_id,
        data ? 'dungeonNameID' AS has_name, (data->>'difficulty')::bigint AS difficulty,
        (data->>'factionID')::bigint AS faction_id, (data->>'archetypeID')::bigint AS archetype,
        COALESCE(data->'connections' @? '$[*].allowedShipsList', false) AS gated
        FROM sde_native.dungeons ORDER BY key::bigint", &[]).await?.iter().map(from_row).collect())
}

pub async fn archetype_titles(ex: &(impl Executor + ?Sized)) -> Result<Vec<(i64, Option<i64>)>, crate::Error> {
    Ok(ex.query("SELECT key::bigint AS id, (data->>'titleID')::bigint AS title_id
        FROM sde_native.archetypes ORDER BY key::bigint", &[]).await?.iter()
        .map(|row| (row.get("id"), row.get("title_id"))).collect())
}
