//! Durable carrier-fighter roster, tubes and irreversible member loss.
//! `game.items` remains the only owner, location and quantity authority.
//! `content_namespace` and `content_version` reference the retained catalogue.
//! Callers own the transaction, World and notifications; these functions never nest one.

pub mod abilities;
pub mod losses;
pub mod members;
pub mod tubes;
pub mod physical_loss;

use crate::Executor;

#[derive(Clone, Debug, PartialEq)]
pub struct Squadron {
    pub item_id: i64,
    pub content_namespace: String,
    pub content_version: String,
    pub roster_generation: i64,
    pub controller_ship_id: Option<i64>,
    pub controller_character_id: Option<i64>,
    pub control_epoch: i64,
    pub state: String,
    pub revision: i64,
}

impl Squadron {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self {
            item_id: row.get("item_id"), content_namespace: row.get("content_namespace"), content_version: row.get("content_version"),
            roster_generation: row.get("roster_generation"), controller_ship_id: row.get("controller_ship_id"),
            controller_character_id: row.get("controller_character_id"), control_epoch: row.get("control_epoch"),
            state: row.get("state"), revision: row.get("revision"),
        }
    }
}

const COLUMNS: &str = "item_id, content_namespace, content_version, roster_generation, controller_ship_id, controller_character_id, control_epoch, state, revision";

pub async fn read(ex: &(impl Executor + ?Sized), item: i64) -> Result<Option<Squadron>, crate::Error> {
    Ok(ex.query_opt(&format!("SELECT {COLUMNS} FROM game.fighter_squadrons WHERE item_id=$1"), &[&item]).await?.map(|row| Squadron::from_row(&row)))
}

pub async fn insert(ex: &(impl Executor + ?Sized), row: &Squadron) -> Result<u64, crate::Error> {
    ex.execute("INSERT INTO game.fighter_squadrons (item_id, content_namespace, content_version, roster_generation, controller_ship_id, controller_character_id, control_epoch, state, revision, member_incarnation_high_water) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,0)",
        &[&row.item_id, &row.content_namespace, &row.content_version, &row.roster_generation, &row.controller_ship_id, &row.controller_character_id, &row.control_epoch, &row.state, &row.revision]).await
}

/// Replaces control identity only when the caller still holds the stored revision.
pub async fn bind(ex: &(impl Executor + ?Sized), item: i64, expected_revision: i64, ship: Option<i64>, character: Option<i64>, epoch: i64, state: &str) -> Result<Option<Squadron>, crate::Error> {
    Ok(ex.query_opt(&format!("UPDATE game.fighter_squadrons SET controller_ship_id=$3, controller_character_id=$4, control_epoch=$5, state=$6, revision=revision+1 WHERE item_id=$1 AND revision=$2 RETURNING {COLUMNS}"),
        &[&item, &expected_revision, &ship, &character, &epoch, &state]).await?.map(|row| Squadron::from_row(&row)))
}

