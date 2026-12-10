//! Durable title ownership and equipment in game.character_titles and
//! game.character_equipped_titles. Mirrors no wire format; callers own identity,
//! transactions and notices. UUIDs use the existing bytea16 convention.
use crate::Executor;
use tokio_postgres::Row;

pub struct Owned { pub title_id: Vec<u8> }
impl Owned { fn from_row(row: &Row) -> Self { Self { title_id: row.get("title_id") } } }

pub async fn owned(ex: &(impl Executor + ?Sized), character: i64, after: Option<&[u8]>, limit: i64) -> Result<Vec<Owned>, crate::Error> {
    Ok(ex.query("SELECT title_id FROM game.character_titles WHERE character_id = $1 AND ($2::bytea IS NULL OR title_id > $2) ORDER BY title_id LIMIT $3", &[&character, &after, &limit]).await?.iter().map(Owned::from_row).collect())
}
pub async fn equipped(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<Vec<u8>>, crate::Error> {
    Ok(ex.query_opt("SELECT title_id FROM game.character_equipped_titles WHERE character_id = $1", &[&character]).await?.map(|row| row.get("title_id")))
}
pub async fn grant(ex: &(impl Executor + ?Sized), character: i64, title: &[u8], at: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("INSERT INTO game.character_titles (character_id, title_id, granted_at) VALUES ($1, $2, $3) ON CONFLICT (character_id, title_id) DO NOTHING", &[&character, &title, &at]).await? != 0)
}
pub async fn equip(ex: &(impl Executor + ?Sized), character: i64, title: &[u8]) -> Result<bool, crate::Error> {
    Ok(ex.execute("INSERT INTO game.character_equipped_titles (character_id, title_id) SELECT character_id, title_id FROM game.character_titles WHERE character_id = $1 AND title_id = $2 ON CONFLICT (character_id) DO UPDATE SET title_id = EXCLUDED.title_id", &[&character, &title]).await? != 0)
}
pub async fn unequip(ex: &(impl Executor + ?Sized), character: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("DELETE FROM game.character_equipped_titles WHERE character_id = $1", &[&character]).await? != 0)
}
/// The composite foreign key cascades the equipped row in this same transaction.
pub async fn revoke(ex: &(impl Executor + ?Sized), character: i64, title: &[u8]) -> Result<bool, crate::Error> {
    Ok(ex.execute("DELETE FROM game.character_titles WHERE character_id = $1 AND title_id = $2", &[&character, &title]).await? != 0)
}
