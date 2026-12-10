//! Research contracts and lazy point anchors in game.research_agents.
//! Agent services own admission, transactions, accrual, fees and notifications.
//! Static agents and fields are supplied from SDE memory, never joined here.
use crate::{Executor, Error};
use tokio_postgres::Row;

pub struct Research {
    pub agent_id: i64,
    pub skill_type_id: i32,
    pub started_at: i64,
    pub updated_at: i64,
    pub accrued_points: f64,
    pub points_per_day: f64,
}
impl Research {
    fn from_row(row: &Row) -> Self {
        Self { agent_id: row.get("agent_id"), skill_type_id: row.get("skill_type_id"),
            started_at: row.get("started_at"), updated_at: row.get("updated_at"),
            accrued_points: row.get("accrued_points"), points_per_day: row.get("points_per_day") }
    }
}
/// Callers serialize all research and trained-skill mutations with lock_character first.
pub async fn list(ex: &(impl Executor + ?Sized), character: i64) -> Result<Vec<Research>, Error> {
    Ok(ex.query("SELECT agent_id, skill_type_id, started_at, updated_at, accrued_points, points_per_day FROM game.research_agents WHERE character_id=$1 ORDER BY agent_id", &[&character]).await?.iter().map(Research::from_row).collect())
}
pub async fn get_locked(ex: &(impl Executor + ?Sized), character: i64, agent: i64) -> Result<Option<Research>, Error> {
    Ok(ex.query_opt("SELECT agent_id, skill_type_id, started_at, updated_at, accrued_points, points_per_day FROM game.research_agents WHERE character_id=$1 AND agent_id=$2 FOR UPDATE", &[&character, &agent]).await?.as_ref().map(Research::from_row))
}
pub async fn insert(ex: &(impl Executor + ?Sized), character: i64, agent: i64, skill: i32, now: i64, rate: f64) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.research_agents (character_id,agent_id,skill_type_id,started_at,updated_at,points_per_day) VALUES ($1,$2,$3,$4,$4,$5) ON CONFLICT DO NOTHING", &[&character,&agent,&skill,&now,&rate]).await? == 1)
}
pub async fn settle(ex: &(impl Executor + ?Sized), character: i64, agent: i64, points: f64, rate: f64, now: i64) -> Result<(), Error> {
    ex.execute("UPDATE game.research_agents SET accrued_points=$3,points_per_day=$4,updated_at=$5 WHERE character_id=$1 AND agent_id=$2", &[&character,&agent,&points,&rate,&now]).await?;
    Ok(())
}
pub async fn remove(ex: &(impl Executor + ?Sized), character: i64, agent: i64) -> Result<bool, Error> {
    Ok(ex.execute("DELETE FROM game.research_agents WHERE character_id=$1 AND agent_id=$2", &[&character,&agent]).await? == 1)
}
