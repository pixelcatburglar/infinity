//! Exclusive real-system leases. The caller validates systems against loaded SDE.
//! Claims share deployment's transaction; terminal release shares final settlement.
use crate::{Error,Executor};
use super::{runs, types::{Lease,RunState}};

/// Claims exactly the three already-created rooms. Unique system_id serializes
/// competing deployments. A false result requires rollback of the deployment.
pub async fn claim(ex: &(impl Executor + ?Sized), run:i64, generation:i64, systems:&[i64;3]) -> Result<bool,Error> {
    let Some(r)=runs::lock(ex,run).await? else {return Ok(false)};
    if r.generation!=generation || r.state!=RunState::Open || r.started_at.is_some() {return Ok(false)}
    let count=ex.execute("INSERT INTO game.abyssal_leases(system_id,run_id,room,generation) SELECT r.system_id,r.run_id,r.room,r.generation FROM game.abyssal_rooms r WHERE r.run_id=$1 AND r.generation=$2 AND r.system_id=($3::bigint[])[r.room::integer] AND r.room BETWEEN 1 AND 3 ORDER BY r.system_id ON CONFLICT DO NOTHING", &[&run,&generation,&&systems[..]]).await?;
    Ok(count==3)
}
pub async fn list(ex: &(impl Executor + ?Sized), run:i64) -> Result<Vec<Lease>,Error> {
    ex.query("SELECT system_id,run_id,room,generation FROM game.abyssal_leases WHERE run_id=$1 ORDER BY room", &[&run]).await?.iter().map(|r|Ok(Lease { system_id:r.try_get("system_id")?,run_id:r.try_get("run_id")?,room:r.try_get("room")?,generation:r.try_get("generation")? })).collect()
}
/// Never recycles a system while even one live member remains inside.
pub async fn release(ex: &(impl Executor + ?Sized), run:i64, generation:i64) -> Result<u64,Error> {
    ex.execute("DELETE FROM game.abyssal_leases l USING game.abyssal_runs r WHERE l.run_id=$1 AND l.generation=$2 AND r.run_id=l.run_id AND r.generation=l.generation AND r.state IN ('completed','lost','evacuated','expired') AND NOT EXISTS(SELECT 1 FROM game.abyssal_members m WHERE m.run_id=r.run_id AND m.state='inside')", &[&run,&generation]).await
}
