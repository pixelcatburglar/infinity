//! Run lifecycle and retained sampled-plan reads; no static definitions are copied.
use crate::{Error, Executor};
use super::types::{Origin, Run, RunState};
use tokio_postgres::Row;

const COLUMNS: &str = "run_id,generation,revision,owner_id,mode_id,tier,weather,content_version,content_digest,sampled_plan::text AS sampled_plan,origin_system_id,origin_x,origin_y,origin_z,created_at,entrance_expires_at,duration,started_at,deadline,entrance_open,state,finished_at";
fn from_row(r: &Row) -> Result<Run, Error> {
    let plan: String = r.try_get("sampled_plan")?;
    Ok(Run {
        run_id:r.try_get("run_id")?, generation:r.try_get("generation")?, revision:r.try_get("revision")?, owner_id:r.try_get("owner_id")?,
        mode_id:r.try_get("mode_id")?, tier:r.try_get("tier")?, weather:r.try_get("weather")?,
        content_version:r.try_get("content_version")?, content_digest:r.try_get("content_digest")?,
        sampled_plan:serde_json::from_str(&plan).map_err(|e|Error::Progress(e.into()))?,
        origin:Origin { system_id:r.try_get("origin_system_id")?, x:r.try_get("origin_x")?, y:r.try_get("origin_y")?, z:r.try_get("origin_z")? },
        created_at:r.try_get("created_at")?, entrance_expires_at:r.try_get("entrance_expires_at")?, duration:r.try_get("duration")?,
        started_at:r.try_get("started_at")?, deadline:r.try_get("deadline")?, entrance_open:r.try_get("entrance_open")?,
        state:RunState::parse(r.try_get("state")?)?, finished_at:r.try_get("finished_at")?,
    })
}
/// Deployment freezes the plan and complete eligible list in the caller's transaction.
/// Keys, three rooms, three leases, objects and members must be inserted before commit.
pub async fn insert(ex: &(impl Executor + ?Sized), r: &Run) -> Result<(), Error> {
    let plan = r.sampled_plan.to_string();
    ex.execute("INSERT INTO game.abyssal_runs(run_id,generation,revision,owner_id,mode_id,tier,weather,content_version,content_digest,sampled_plan,origin_system_id,origin_x,origin_y,origin_z,created_at,entrance_expires_at,duration,started_at,deadline,entrance_open,state,finished_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10::text::jsonb,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22)", &[&r.run_id,&r.generation,&r.revision,&r.owner_id,&r.mode_id,&r.tier,&r.weather,&r.content_version,&r.content_digest,&plan,&r.origin.system_id,&r.origin.x,&r.origin.y,&r.origin.z,&r.created_at,&r.entrance_expires_at,&r.duration,&r.started_at,&r.deadline,&r.entrance_open,&r.state.as_str(),&r.finished_at]).await?;
    Ok(())
}
pub async fn get(ex: &(impl Executor + ?Sized), run: i64) -> Result<Option<Run>, Error> {
    ex.query_opt(&format!("SELECT {COLUMNS} FROM game.abyssal_runs WHERE run_id=$1"), &[&run]).await?.as_ref().map(from_row).transpose()
}
/// Common lock order: run, then members by character ID, then objects by object ID.
pub async fn lock(ex: &(impl Executor + ?Sized), run: i64) -> Result<Option<Run>, Error> {
    ex.query_opt(&format!("SELECT {COLUMNS} FROM game.abyssal_runs WHERE run_id=$1 FOR UPDATE"), &[&run]).await?.as_ref().map(from_row).transpose()
}
/// Startup evacuates live runs and cleans terminal runs still holding leases.
/// Terminal rows must never restart rooms or return members a second time.
pub async fn active(ex: &(impl Executor + ?Sized)) -> Result<Vec<Run>, Error> {
    ex.query(&format!("SELECT {COLUMNS} FROM game.abyssal_runs r WHERE state IN ('open','running','evacuating') OR EXISTS(SELECT 1 FROM game.abyssal_leases l WHERE l.run_id=r.run_id) ORDER BY run_id"), &[]).await?.iter().map(from_row).collect()
}
pub async fn begin_evacuation(ex: &(impl Executor + ?Sized), run: i64, generation: i64, revision: i64, _at: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.abyssal_runs SET state='evacuating',entrance_open=false,revision=revision+1 WHERE run_id=$1 AND generation=$2 AND revision=$3 AND state IN ('open','running')", &[&run,&generation,&revision]).await? == 1)
}
/// Finalization never marks surviving hulls disposed. Return/loss/evacuation must
/// settle each member with its real asset owner before the run can terminate.
pub async fn finish(ex: &(impl Executor + ?Sized), run: i64, generation: i64, revision: i64, state: RunState, at: i64) -> Result<bool, Error> {
    let finished=ex.execute("UPDATE game.abyssal_runs r SET state=$4,finished_at=$5,entrance_open=false,revision=revision+1 WHERE run_id=$1 AND generation=$2 AND revision=$3 AND state IN ('open','running','evacuating') AND $4 IN ('completed','lost','evacuated','expired') AND NOT EXISTS(SELECT 1 FROM game.abyssal_members m WHERE m.run_id=r.run_id AND m.state='inside') AND ($4<>'completed' OR EXISTS(SELECT 1 FROM game.abyssal_members m WHERE m.run_id=r.run_id AND m.state='returned')) AND ($4<>'evacuated' OR r.state='evacuating')", &[&run,&generation,&revision,&state.as_str(),&at]).await? == 1;
    if finished { super::members::exclude_nonentrants(ex,run,generation,at).await?; }
    Ok(finished)
}
/// Unused co-op entrance expiry never starts or resets the combat clock.
pub async fn expire_entrance(ex: &(impl Executor + ?Sized), run: i64, generation: i64, at: i64) -> Result<bool, Error> {
    let closed=ex.execute("UPDATE game.abyssal_runs SET entrance_open=false,revision=revision+1 WHERE run_id=$1 AND generation=$2 AND entrance_open AND entrance_expires_at<=$3 AND state IN ('open','running')", &[&run,&generation,&at]).await? == 1;
    if closed { super::members::exclude_nonentrants(ex,run,generation,at).await?; }
    Ok(closed)
}
