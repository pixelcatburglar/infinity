//! Three real room identities and their durable publication markers.
use crate::{Error, Executor};
use super::types::Room;
use tokio_postgres::Row;
fn from_row(r: &Row) -> Result<Room,Error> {
    Ok(Room { run_id:r.try_get("run_id")?,room:r.try_get("room")?,system_id:r.try_get("system_id")?,generation:r.try_get("generation")?,revision:r.try_get("revision")?,activated:r.try_get("activated")? })
}
pub async fn insert(ex: &(impl Executor + ?Sized), r: &Room) -> Result<(),Error> {
    ex.execute("INSERT INTO game.abyssal_rooms(run_id,room,system_id,generation,revision,activated) SELECT $1,$2,$3,$4,$5,$6 FROM game.abyssal_runs WHERE run_id=$1 AND generation=$4 AND state='open' AND started_at IS NULL", &[&r.run_id,&r.room,&r.system_id,&r.generation,&r.revision,&r.activated]).await.and_then(|count|if count==1 {Ok(())}else{Err(Error::StaleSnapshot("Abyss room creation closed"))})
}
pub async fn list(ex: &(impl Executor + ?Sized), run: i64) -> Result<Vec<Room>,Error> {
    ex.query("SELECT run_id,room,system_id,generation,revision,activated FROM game.abyssal_rooms WHERE run_id=$1 ORDER BY room", &[&run]).await?.iter().map(from_row).collect()
}
/// A marker for the initial real spawn only. Recovery evacuates; it never uses
/// this marker to restart a wave or regenerate objects.
pub async fn activate(ex: &(impl Executor + ?Sized), run:i64, room:i64, generation:i64) -> Result<bool,Error> {
    let Some(r)=super::runs::lock(ex,run).await? else {return Ok(false)};
    if r.generation!=generation || !matches!(r.state,super::types::RunState::Open|super::types::RunState::Running) {return Ok(false)}
    Ok(ex.execute("UPDATE game.abyssal_rooms a SET activated=true,revision=a.revision+1 FROM game.abyssal_runs r WHERE a.run_id=$1 AND a.room=$2 AND a.generation=$3 AND NOT a.activated AND r.run_id=a.run_id AND r.generation=a.generation AND r.state IN ('open','running')", &[&run,&room,&generation]).await?==1)
}
pub async fn cleared(ex: &(impl Executor + ?Sized), run:i64, room:i64, generation:i64) -> Result<bool,Error> {
    Ok(ex.query_opt("SELECT room FROM game.abyssal_rooms r WHERE run_id=$1 AND room=$2 AND generation=$3 AND activated AND NOT EXISTS(SELECT 1 FROM game.abyssal_objects o WHERE o.run_id=r.run_id AND o.room=r.room AND o.generation=r.generation AND o.kind='required_npc' AND o.accepted_death_at IS NULL)", &[&run,&room,&generation]).await?.is_some())
}
