//! Biography persistence for `charMgr`, mirroring
//! `eve/client/script/ui/shared/neocom/charsheet/bioPanel.py`.
//! Uses `game.characters.description`; validation and wire values belong to services.
//! No separate biography cache or history is maintained.
use crate::{Error, Executor};
use tokio_postgres::Row;

struct Description { description: String }
impl Description {
    fn from_row(row: &Row) -> Self { Self { description: row.get("description") } }
}

pub async fn get(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<String>, Error> {
    Ok(ex.query_opt("SELECT description FROM game.characters WHERE character_id = $1", &[&character])
        .await?.as_ref().map(Description::from_row).map(|row| row.description))
}

pub async fn set(ex: &(impl Executor + ?Sized), character: i64, user: i64, description: &str) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.characters SET description = $3 WHERE character_id = $1 AND user_id = $2 AND NOT deleted",
        &[&character, &user, &description]).await? > 0)
}
