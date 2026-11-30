//! Skill queue reads, writes and finished-entry collection in `game.skill_queue`.
//! This DAO has no direct client mirror or wire contract; owning services supply those.
//! Training timing, transactions, refusals, notifications and World are caller concerns.
//! Insertions use one ordered UNNEST batch; callers own whole-queue replacement.
//! start_time/end_time hold the full queue state: an all-None head is paused; a
//! Some/None head is active but blocked by a zero training rate; rows past a
//! stopped time cursor carry no times. `active_characters` selects rows with a
//! finite end_time, so blocked queues keep no training deadline and are not
//! seeded for wakeup; they recover through real attribute or expiry changes.
use crate::Executor;
use crate::Error;
use tokio_postgres::Row;

#[derive(Clone, PartialEq, Eq)]
pub struct QueueEntry { pub position: i32, pub type_id: i32, pub to_level: i32, pub start_sp: i64, pub dest_sp: i64, pub start_time: Option<i64>, pub end_time: Option<i64> }
impl QueueEntry { fn from_row(r: &Row) -> Self { Self { position: r.get("position"), type_id: r.get("type_id"), to_level: r.get("to_level"), start_sp: r.get("start_sp"), dest_sp: r.get("dest_sp"), start_time: r.get("start_time"), end_time: r.get("end_time") } } }
pub struct Active { pub type_id: i32, pub start_sp: i64, pub dest_sp: i64, pub start_time: Option<i64>, pub end_time: Option<i64> }
impl Active { fn from_row(r: &Row) -> Self { Self { type_id: r.get("type_id"), start_sp: r.get("start_sp"), dest_sp: r.get("dest_sp"), start_time: r.get("start_time"), end_time: r.get("end_time") } } }
pub async fn active_characters(ex: &(impl Executor + ?Sized)) -> Result<Vec<i64>, Error> {
    Ok(ex.query("SELECT character_id FROM game.skill_queue WHERE position = 0 AND end_time IS NOT NULL ORDER BY character_id", &[]).await?.iter().map(|r| r.get("character_id")).collect())
}
pub async fn active(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<Option<Active>, Error> {
    Ok(ex.query_opt("SELECT type_id, start_sp, dest_sp, start_time, end_time FROM game.skill_queue WHERE character_id = $1 AND position = 0", &[&char_id]).await?.as_ref().map(Active::from_row))
}
pub async fn list(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<Vec<QueueEntry>, Error> {
    Ok(ex.query("SELECT position, type_id, to_level, start_sp, dest_sp, start_time, end_time\n             FROM game.skill_queue WHERE character_id = $1 ORDER BY position", &[&char_id]).await?.iter().map(QueueEntry::from_row).collect())
}
pub async fn clear(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<(), Error> {
    ex.execute("DELETE FROM game.skill_queue WHERE character_id = $1", &[&char_id]).await?; Ok(())
}
pub async fn insert_many(ex: &(impl Executor + ?Sized), char_id: i64, entries: &[QueueEntry]) -> Result<(), Error> {
    if entries.is_empty() { return Ok(()); }
    let positions: Vec<_> = entries.iter().map(|row| row.position).collect();
    let types: Vec<_> = entries.iter().map(|row| row.type_id).collect();
    let levels: Vec<_> = entries.iter().map(|row| row.to_level).collect();
    let starts: Vec<_> = entries.iter().map(|row| row.start_sp).collect();
    let destinations: Vec<_> = entries.iter().map(|row| row.dest_sp).collect();
    let start_times: Vec<_> = entries.iter().map(|row| row.start_time).collect();
    let end_times: Vec<_> = entries.iter().map(|row| row.end_time).collect();
    ex.execute("INSERT INTO game.skill_queue (character_id, position, type_id, to_level, start_sp, dest_sp, start_time, end_time)
                SELECT $1, position, type_id, to_level, start_sp, dest_sp, start_time, end_time
                FROM UNNEST($2::integer[], $3::integer[], $4::integer[], $5::bigint[], $6::bigint[], $7::bigint[], $8::bigint[])
                AS rows(position, type_id, to_level, start_sp, dest_sp, start_time, end_time)
                ORDER BY position",
        &[&char_id, &positions, &types, &levels, &starts, &destinations, &start_times, &end_times]).await?;
    Ok(())
}
