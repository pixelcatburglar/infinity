//! Live player-name candidates for universal search.
//! Supports `eve/client/script/ui/util/searchUtil.py` Query/QuickQuery consumers.
//! Reads only active `game.characters`, `game.corporations` and `game.alliances`.
//! Matching and the global result cap belong to the shared service engine.
//! Keyset pages bound candidate memory; callers continue through nonmatches.
//! No static tables, cached names or SQL wildcard matching are used.

use crate::{Error, Executor};
use infinity_core::consts::search;
use tokio_postgres::Row;

pub struct Candidate {
    pub group: i64,
    pub id: i64,
    pub name: String,
    pub alt_name: Option<String>,
}

impl Candidate {
    fn from_row(row: &Row) -> Self {
        Self { group: row.get("result_type"), id: row.get("entity_id"),
            name: row.get("name"), alt_name: row.get("alt_name") }
    }
}

/// Read one keyset page, not a truncated search result.
/// Group IDs and the exclusive continuation key are SQL parameters.
pub async fn candidates(
    ex: &(impl Executor + ?Sized), groups: &[i64], after: Option<(i64, i64)>,
) -> Result<Vec<Candidate>, Error> {
    let (group, id) = after.unzip();
    Ok(ex.query(
        "SELECT $2::bigint AS result_type, character_id AS entity_id, name, NULL::text AS alt_name
         FROM game.characters WHERE NOT deleted AND $2 = ANY($1::bigint[])
           AND ($5::bigint IS NULL OR ($2::bigint, character_id) > ($5, $6))
         UNION ALL
         SELECT $3::bigint AS result_type, corporation_id AS entity_id, name, ticker AS alt_name
         FROM game.corporations WHERE NOT deleted AND $3 = ANY($1::bigint[])
           AND ($5::bigint IS NULL OR ($3::bigint, corporation_id) > ($5, $6))
         UNION ALL
         SELECT $4::bigint AS result_type, alliance_id AS entity_id, name, short_name AS alt_name
         FROM game.alliances WHERE NOT deleted AND $4 = ANY($1::bigint[])
           AND ($5::bigint IS NULL OR ($4::bigint, alliance_id) > ($5, $6))
         ORDER BY result_type, entity_id LIMIT $7",
        &[&groups, &search::CHARACTER, &search::CORPORATION, &search::ALLIANCE,
          &group, &id, &(search::MAX_RESULT_COUNT as i64)],
    ).await?.iter().map(Candidate::from_row).collect())
}
