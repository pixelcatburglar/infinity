//! Frozen eligible membership and guarded transfers, sharing the real movement/loss transaction.
use crate::{Error, Executor};
use super::{runs, types::{Member, MemberKey, MemberState, RunState}};
use tokio_postgres::Row;

const COLUMNS: &str = "run_id,character_id,ship_id,generation,revision,room,state,entered_at,finished_at";
fn from_row(r: &Row) -> Result<Member, Error> {
    Ok(Member { run_id:r.try_get("run_id")?, character_id:r.try_get("character_id")?, ship_id:r.try_get("ship_id")?, generation:r.try_get("generation")?, revision:r.try_get("revision")?, room:r.try_get("room")?, state:MemberState::parse(r.try_get("state")?)?, entered_at:r.try_get("entered_at")?, finished_at:r.try_get("finished_at")? })
}
pub async fn insert(ex: &(impl Executor + ?Sized), m: &Member) -> Result<(), Error> {
    ex.execute("INSERT INTO game.abyssal_members(run_id,character_id,ship_id,generation,revision,room,state,entered_at,finished_at) SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9 FROM game.abyssal_runs WHERE run_id=$1 AND generation=$4 AND state='open' AND started_at IS NULL", &[&m.run_id,&m.character_id,&m.ship_id,&m.generation,&m.revision,&m.room,&m.state.as_str(),&m.entered_at,&m.finished_at]).await.and_then(|count| if count==1 { Ok(()) } else { Err(Error::StaleSnapshot("Abyss membership already frozen")) })
}
pub async fn get(ex: &(impl Executor + ?Sized), run: i64, character: i64) -> Result<Option<Member>, Error> {
    ex.query_opt(&format!("SELECT {COLUMNS} FROM game.abyssal_members WHERE run_id=$1 AND character_id=$2"), &[&run,&character]).await?.as_ref().map(from_row).transpose()
}
/// Reconnect uses this before ordinary presence reconciliation. Never cold-load
/// a hull over the live actor identified by this membership.
pub async fn for_character(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<Member>, Error> {
    ex.query_opt(&format!("SELECT {COLUMNS} FROM game.abyssal_members WHERE character_id=$1 AND state='inside'"), &[&character]).await?.as_ref().map(from_row).transpose()
}
/// Admission checks both frozen non-entrants and live occupants once at the
/// boundary; deployment's unique constraint remains the concurrent race guard.
pub async fn reserved_for_character(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<Member>, Error> {
    ex.query_opt(&format!("SELECT {COLUMNS} FROM game.abyssal_members WHERE character_id=$1 AND state IN ('eligible','inside')"), &[&character]).await?.as_ref().map(from_row).transpose()
}
pub async fn list(ex: &(impl Executor + ?Sized), run: i64) -> Result<Vec<Member>, Error> {
    ex.query(&format!("SELECT {COLUMNS} FROM game.abyssal_members WHERE run_id=$1 ORDER BY character_id"), &[&run]).await?.iter().map(from_row).collect()
}
/// First successful entry starts the absolute deadline. Caller persists the
/// checkpoint transfer in this transaction; a miss must roll it back.
pub async fn enter(ex: &(impl Executor + ?Sized), k: MemberKey, at: i64) -> Result<Option<Member>, Error> {
    let Some(run) = runs::lock(ex,k.run_id).await? else { return Ok(None) };
    if run.generation!=k.generation || !run.entrance_open || !matches!(run.state,RunState::Open|RunState::Running) || at>=run.entrance_expires_at || run.deadline.is_some_and(|deadline| at>=deadline) { return Ok(None); }
    let member = ex.query_opt(&format!("UPDATE game.abyssal_members SET state='inside',room=1,entered_at=$6,revision=revision+1 WHERE run_id=$1 AND character_id=$2 AND ship_id=$3 AND generation=$4 AND revision=$5 AND state='eligible' AND EXISTS(SELECT 1 FROM game.abyssal_leases l WHERE l.run_id=$1 AND l.generation=$4 HAVING count(*)=3) RETURNING {COLUMNS}"), &[&k.run_id,&k.character_id,&k.ship_id,&k.generation,&k.revision,&at]).await?;
    if member.is_none() { return Ok(None); }
    ex.execute("UPDATE game.abyssal_runs SET started_at=COALESCE(started_at,$2),deadline=COALESCE(deadline,$2+duration),state='running',revision=revision+1 WHERE run_id=$1", &[&k.run_id,&at]).await?;
    member.as_ref().map(from_row).transpose()
}
/// Gate identity is persisted with its run, room and generation. Every required
/// NPC must have an accepted death, not merely have disappeared from an actor.
pub async fn advance(ex: &(impl Executor + ?Sized), k: MemberKey, from_room: i64, gate_id: i64, at: i64) -> Result<Option<Member>, Error> {
    let Some(run)=runs::lock(ex,k.run_id).await? else { return Ok(None) };
    if run.generation!=k.generation || run.state!=RunState::Running || run.deadline.is_none_or(|deadline| at>=deadline) { return Ok(None); }
    let member=ex.query_opt(&format!("UPDATE game.abyssal_members m SET room=room+1,revision=revision+1 WHERE run_id=$1 AND character_id=$2 AND ship_id=$3 AND generation=$4 AND revision=$5 AND state='inside' AND room=$6 AND room<3 AND EXISTS(SELECT 1 FROM game.abyssal_objects o WHERE o.object_id=$7 AND o.run_id=m.run_id AND o.room=m.room AND o.generation=m.generation AND o.kind='inner_gate') AND NOT EXISTS(SELECT 1 FROM game.abyssal_objects o WHERE o.run_id=m.run_id AND o.room=m.room AND o.generation=m.generation AND o.kind='required_npc' AND o.accepted_death_at IS NULL) RETURNING {COLUMNS}"), &[&k.run_id,&k.character_id,&k.ship_id,&k.generation,&k.revision,&from_room,&gate_id]).await?;
    if member.is_some() {
        ex.execute("UPDATE game.abyssal_runs SET entrance_open=false,revision=revision+1 WHERE run_id=$1 AND entrance_open", &[&k.run_id]).await?;
        exclude_nonentrants(ex,k.run_id,k.generation,at).await?;
    }
    member.as_ref().map(from_row).transpose()
}
pub async fn return_home(ex: &(impl Executor + ?Sized), k: MemberKey, gate_id: i64, at: i64) -> Result<Option<Member>, Error> {
    let Some(run)=runs::lock(ex,k.run_id).await? else { return Ok(None) };
    if run.generation!=k.generation || run.state!=RunState::Running || run.deadline.is_none_or(|deadline| at>=deadline) { return Ok(None); }
    ex.query_opt(&format!("UPDATE game.abyssal_members m SET state='returned',finished_at=$7,revision=revision+1 WHERE run_id=$1 AND character_id=$2 AND ship_id=$3 AND generation=$4 AND revision=$5 AND state='inside' AND room=3 AND EXISTS(SELECT 1 FROM game.abyssal_objects o WHERE o.object_id=$6 AND o.run_id=m.run_id AND o.room=m.room AND o.generation=m.generation AND o.kind='end_gate') AND NOT EXISTS(SELECT 1 FROM game.abyssal_objects o WHERE o.run_id=m.run_id AND o.room=m.room AND o.generation=m.generation AND o.kind='required_npc' AND o.accepted_death_at IS NULL) RETURNING {COLUMNS}"), &[&k.run_id,&k.character_id,&k.ship_id,&k.generation,&k.revision,&gate_id,&at]).await?.as_ref().map(from_row).transpose()
}
/// Call only from the authoritative hull+body loss transaction. Deadline equality
/// is deliberately accepted here: it loses, and can never be used as an exit.
pub async fn lose(ex: &(impl Executor + ?Sized), k: MemberKey, at: i64) -> Result<Option<Member>, Error> {
    settle(ex,k,MemberState::Lost,at).await
}
/// Crash/shutdown uses the existing transfer owner, without restoring condition.
pub async fn evacuate(ex: &(impl Executor + ?Sized), k: MemberKey, at: i64) -> Result<Option<Member>, Error> {
    settle(ex,k,MemberState::Evacuated,at).await
}
async fn settle(ex: &(impl Executor + ?Sized), k: MemberKey, state: MemberState, at: i64) -> Result<Option<Member>, Error> {
    let Some(run)=runs::lock(ex,k.run_id).await? else { return Ok(None) };
    if run.generation!=k.generation || !matches!(run.state,RunState::Running|RunState::Evacuating) || (state==MemberState::Evacuated && run.state!=RunState::Evacuating) { return Ok(None); }
    ex.query_opt(&format!("UPDATE game.abyssal_members SET state=$6,finished_at=$7,revision=revision+1 WHERE run_id=$1 AND character_id=$2 AND ship_id=$3 AND generation=$4 AND revision=$5 AND state='inside' RETURNING {COLUMNS}"), &[&k.run_id,&k.character_id,&k.ship_id,&k.generation,&k.revision,&state.as_str(),&at]).await?.as_ref().map(from_row).transpose()
}
/// Frozen non-entrants never receive an evacuation or refund, and must not keep
/// the active-character/ship reservation after the entrance closes.
pub async fn exclude_nonentrants(ex: &(impl Executor + ?Sized), run: i64, generation: i64, at: i64) -> Result<u64, Error> {
    ex.execute("UPDATE game.abyssal_members m SET state='excluded',finished_at=$3,revision=m.revision+1 FROM game.abyssal_runs r WHERE m.run_id=$1 AND m.generation=$2 AND m.state='eligible' AND r.run_id=m.run_id AND r.generation=m.generation AND NOT r.entrance_open", &[&run,&generation,&at]).await
}
