//! Durable fuel-exhaustion boundaries, not a polling maintenance loop.
//! Calendar jobs carry source epoch/revision; stale jobs never restart a player
//! OFFLINE upgrade. Reads and system load reconcile through the same kernel.
use std::{future::Future,pin::Pin,sync::Arc};
use infinity_storage::{Executor,dao::sov_upgrades as dao,jobs::Job};
use infinity_service::call::{CallError,db_err};
use crate::{db::Db,space::World,scheduler};
use super::{model::Resources,simulation::State};
const KIND:&str="sov-upgrade.exhaustion";
pub(crate) fn registration()->scheduler::Registration {scheduler::register(KIND,handle)}
pub(crate) async fn schedule(ex:&(impl Executor+?Sized),state:&State)->Result<(),CallError> {
    dao::cancel_jobs(ex,state.row.hub).await.map_err(db_err)?;
    if let Some(due)=state.next_due().filter(|_|!state.row.frozen) {
        scheduler::schedule(ex,&Job{id:format!("{KIND}:{}:{}",state.row.hub,state.row.effects_revision),kind:KIND.into(),due_at:due,payload:serde_json::json!({"hub":state.row.hub,"epoch":state.row.epoch,"revision":state.row.effects_revision}).to_string()}).await.map_err(db_err)?;
    }
    Ok(())
}
fn handle(db:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>> {
    Box::pin(async move {
        let payload:serde_json::Value=serde_json::from_str(&job.payload)?;
        let hub=payload["hub"].as_i64().ok_or_else(||anyhow::anyhow!("upgrade job missing hub"))?;
        let Some(row)=dao::read(&db,hub).await? else{return Ok(())};
        if Some(row.epoch)!=payload["epoch"].as_i64() || Some(row.effects_revision)!=payload["revision"].as_i64() {return Ok(());}
        let resources=Resources{db,sde:world.sde().clone(),world};
        super::recovery::advance(&resources,hub).await.map_err(|e|anyhow::anyhow!("{e:?}"))
    })
}
