//! Durable legacy task state and cumulative counters for monolithTaskTrackerMgr.
//! Mirrors monolith_task_tracker/client/monolithTaskTrackerSvc.py using independent
//! game.legacy_achievement_states/statistics; no UUID achievements or rewards.
use crate::{Error, Executor};
use tokio_postgres::Row;

pub struct State { pub has_ever_warped: bool, pub completed: String }
impl State {
    fn from_row(row: &Row) -> Self { Self { has_ever_warped: row.get("has_ever_warped"), completed: row.get("completed") } }
}
pub struct Statistic { pub event: String, pub value: i64 }
impl Statistic {
    fn from_row(row: &Row) -> Self { Self { event: row.get("event_name"), value: row.get("value") } }
}
pub async fn state(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<State>, Error> {
    Ok(ex.query_opt("SELECT has_ever_warped, completed_dict::text AS completed FROM game.legacy_achievement_states WHERE character_id=$1", &[&character]).await?.as_ref().map(State::from_row))
}
/// Serialize counter folds and completion decisions for one character.
pub async fn lock(ex: &(impl Executor + ?Sized), character: i64) -> Result<State, Error> {
    ex.execute("INSERT INTO game.legacy_achievement_states(character_id) VALUES($1) ON CONFLICT DO NOTHING", &[&character]).await?;
    Ok(State::from_row(&ex.query_one("SELECT has_ever_warped, completed_dict::text AS completed FROM game.legacy_achievement_states WHERE character_id=$1 FOR UPDATE", &[&character]).await?))
}
pub async fn statistics(ex: &(impl Executor + ?Sized), character: i64) -> Result<Vec<Statistic>, Error> {
    Ok(ex.query("SELECT event_name,value FROM game.legacy_achievement_statistics WHERE character_id=$1 ORDER BY event_name", &[&character]).await?.iter().map(Statistic::from_row).collect())
}
pub async fn snapshot(ex: &(impl Executor + ?Sized), character: i64, event: &str, value: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.legacy_achievement_statistics(character_id,event_name,value) VALUES($1,$2,$3) ON CONFLICT(character_id,event_name) DO UPDATE SET value=GREATEST(game.legacy_achievement_statistics.value,EXCLUDED.value)", &[&character,&event,&value]).await?;
    Ok(())
}
pub async fn increment(ex: &(impl Executor + ?Sized), character: i64, event: &str, value: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.legacy_achievement_statistics(character_id,event_name,value) VALUES($1,$2,$3) ON CONFLICT(character_id,event_name) DO UPDATE SET value=game.legacy_achievement_statistics.value+EXCLUDED.value", &[&character,&event,&value]).await?;
    Ok(())
}
pub async fn complete(ex: &(impl Executor + ?Sized), character: i64, achievement: i64, at: i64) -> Result<bool, Error> {
    let key = achievement.to_string();
    Ok(ex.execute("UPDATE game.legacy_achievement_states SET completed_dict=completed_dict || jsonb_build_object($2::text,$3::bigint) WHERE character_id=$1 AND NOT completed_dict ? $2::text", &[&character,&key,&at]).await? != 0)
}
pub async fn mark_warp_completed(ex: &(impl Executor + ?Sized), character: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.legacy_achievement_states(character_id,has_ever_warped) VALUES($1,true) ON CONFLICT(character_id) DO UPDATE SET has_ever_warped=true WHERE NOT game.legacy_achievement_states.has_ever_warped", &[&character]).await?;
    Ok(())
}
