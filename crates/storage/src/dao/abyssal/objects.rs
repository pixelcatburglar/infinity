//! Object identity, authoritative accepted deaths and one-time loot materialization.
//! Objects are not inventories: ordinary cargo rows and accepted loot remain with
//! the existing inventory owner. No hitpoints or ammunition are persisted here.
use crate::{Error,Executor};
use super::{runs,types::{Object,ObjectKind,RunState}};
use tokio_postgres::Row;
const COLUMNS:&str="object_id,run_id,room,generation,revision,kind,accepted_death_at,loot_claimed_at";
fn from_row(r:&Row)->Result<Object,Error> {
    Ok(Object {object_id:r.try_get("object_id")?,run_id:r.try_get("run_id")?,room:r.try_get("room")?,generation:r.try_get("generation")?,revision:r.try_get("revision")?,kind:ObjectKind::parse(r.try_get("kind")?)?,accepted_death_at:r.try_get("accepted_death_at")?,loot_claimed_at:r.try_get("loot_claimed_at")?})
}
/// Freeze every planned required-NPC identity before entry, including later-room
/// spawns, so an unspawned wave can never accidentally count as a cleared room.
pub async fn insert(ex:&(impl Executor+?Sized),o:&Object)->Result<(),Error> {
    ex.execute("INSERT INTO game.abyssal_objects(object_id,run_id,room,generation,revision,kind,accepted_death_at,loot_claimed_at) SELECT $1,$2,$3,$4,$5,$6,$7,$8 FROM game.abyssal_runs r WHERE r.run_id=$2 AND r.generation=$4 AND r.state='open' AND r.started_at IS NULL", &[&o.object_id,&o.run_id,&o.room,&o.generation,&o.revision,&o.kind.as_str(),&o.accepted_death_at,&o.loot_claimed_at]).await.and_then(|count|if count==1 {Ok(())}else{Err(Error::StaleSnapshot("Abyss object plan already frozen"))})
}
pub async fn get(ex:&(impl Executor+?Sized),object:i64)->Result<Option<Object>,Error> {
    ex.query_opt(&format!("SELECT {COLUMNS} FROM game.abyssal_objects WHERE object_id=$1"), &[&object]).await?.as_ref().map(from_row).transpose()
}
pub async fn list(ex:&(impl Executor+?Sized),run:i64)->Result<Vec<Object>,Error> {
    ex.query(&format!("SELECT {COLUMNS} FROM game.abyssal_objects WHERE run_id=$1 ORDER BY object_id"), &[&run]).await?.iter().map(from_row).collect()
}
/// Shares the accepted combat-death transaction; despawn, evacuation and actor
/// unload must never call this. Stale generation/revision is a harmless refusal.
pub async fn accepted_death(ex:&(impl Executor+?Sized),object:i64,run:i64,room:i64,generation:i64,revision:i64,at:i64)->Result<Option<Object>,Error> {
    let Some(r)=runs::lock(ex,run).await? else{return Ok(None)};
    if r.generation!=generation || r.state!=RunState::Running || r.deadline.is_none_or(|deadline|at>=deadline) {return Ok(None)}
    ex.query_opt(&format!("UPDATE game.abyssal_objects SET accepted_death_at=$6,revision=revision+1 WHERE object_id=$1 AND run_id=$2 AND room=$3 AND generation=$4 AND revision=$5 AND accepted_death_at IS NULL AND kind IN ('required_npc','optional_npc','loot_target') RETURNING {COLUMNS}"), &[&object,&run,&room,&generation,&revision,&at]).await?.as_ref().map(from_row).transpose()
}
/// Once-only claim for creation of the pre-sampled cache cargo, not a pickup.
/// Insert real item rows in this same transaction; failed materialization rolls
/// this marker back. Ordinary looting never consumes or resets this marker.
pub async fn claim_loot(ex:&(impl Executor+?Sized),object:i64,run:i64,room:i64,generation:i64,revision:i64,at:i64)->Result<Option<Object>,Error> {
    let Some(r)=runs::lock(ex,run).await? else{return Ok(None)};
    if r.generation!=generation || r.state!=RunState::Running || r.deadline.is_none_or(|deadline|at>=deadline) {return Ok(None)}
    ex.query_opt(&format!("UPDATE game.abyssal_objects SET loot_claimed_at=$6,revision=revision+1 WHERE object_id=$1 AND run_id=$2 AND room=$3 AND generation=$4 AND revision=$5 AND kind='loot_target' AND accepted_death_at IS NOT NULL AND loot_claimed_at IS NULL RETURNING {COLUMNS}"), &[&object,&run,&room,&generation,&revision,&at]).await?.as_ref().map(from_row).transpose()
}
