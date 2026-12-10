//! Private notebook SQL for `charMgr`, matching
//! `eve/client/script/ui/shared/neocom/notepad.py`.
//! Uses `game.owner_notes`, its dedicated sequence and active account-owned characters.
//! Repeated labels are intentional: settings occupy multiple ordered chunks.
//! Services own argument validation, refusals and wire encoding.
use crate::{Error, Executor};
use tokio_postgres::Row;

pub struct Label { pub note_id: i64, pub label: String }
impl Label {
    fn from_row(row: &Row) -> Self { Self { note_id: row.get("note_id"), label: row.get("label") } }
}
pub struct Note { pub note_id: i64, pub label: String, pub note: String }
impl Note {
    fn from_row(row: &Row) -> Self {
        Self { note_id: row.get("note_id"), label: row.get("label"), note: row.get("note") }
    }
}
struct Id { note_id: i64 }
impl Id {
    fn from_row(row: &Row) -> Self { Self { note_id: row.get("note_id") } }
}
struct Active { active: bool }
impl Active {
    fn from_row(row: &Row) -> Self { Self { active: row.get("active") } }
}

pub async fn list(ex: &(impl Executor + ?Sized), owner: i64) -> Result<Vec<Label>, Error> {
    Ok(ex.query("SELECT note_id, label FROM game.owner_notes WHERE owner_id = $1 ORDER BY note_id", &[&owner])
        .await?.iter().map(Label::from_row).collect())
}
pub async fn get(ex: &(impl Executor + ?Sized), owner: i64, note_id: i64) -> Result<Option<Note>, Error> {
    Ok(ex.query_opt("SELECT note_id, label, note FROM game.owner_notes WHERE owner_id = $1 AND note_id = $2",
        &[&owner, &note_id]).await?.as_ref().map(Note::from_row))
}
pub async fn add(ex: &(impl Executor + ?Sized), owner: i64, user: i64, label: &str, note: &str) -> Result<Option<i64>, Error> {
    Ok(ex.query_opt("INSERT INTO game.owner_notes (note_id, owner_id, label, note)
        SELECT nextval('game.owner_notes_note_id_seq'), character_id, $3, $4 FROM game.characters
        WHERE character_id = $1 AND user_id = $2 AND NOT deleted RETURNING note_id",
        &[&owner, &user, &label, &note]).await?.as_ref().map(Id::from_row).map(|row| row.note_id))
}
pub async fn edit(ex: &(impl Executor + ?Sized), owner: i64, user: i64, note_id: i64, label: &str, note: Option<&str>) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.owner_notes n SET label = $4, note = COALESCE($5::text, n.note)
        WHERE n.owner_id = $1 AND n.note_id = $3
        AND EXISTS (SELECT 1 FROM game.characters c WHERE c.character_id = $1 AND c.user_id = $2 AND NOT c.deleted)",
        &[&owner, &user, &note_id, &label, &note]).await? > 0)
}
pub async fn remove(ex: &(impl Executor + ?Sized), owner: i64, user: i64, note_id: i64) -> Result<bool, Error> {
    let row = ex.query_one("WITH active AS (
        SELECT character_id FROM game.characters WHERE character_id = $1 AND user_id = $2 AND NOT deleted
        ), removed AS (
        DELETE FROM game.owner_notes WHERE owner_id IN (SELECT character_id FROM active) AND note_id = $3
        ) SELECT EXISTS (SELECT 1 FROM active) AS active", &[&owner, &user, &note_id]).await?;
    Ok(Active::from_row(&row).active)
}
