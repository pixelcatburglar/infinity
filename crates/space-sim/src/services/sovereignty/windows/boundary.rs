//! Durable daily-window display boundaries, not capture progression.
//! These jobs only publish committed projections through the existing outbox
//! publication shape; unloaded systems are never started and no score accrues.
use std::{future::Future, pin::Pin, sync::Arc};
use serde::{Deserialize, Serialize};
use infinity_storage::{Executor, jobs::Job, dao::sovereignty::{capture, structures, windows::{self, WindowRow}}};
use infinity_service::call::{db_err, CallError};
use crate::{db::Db, scheduler, space::World};
use crate::services::sovereignty::{CommittedPublication, HubPublication};
const KIND: &str = "sovereignty.window_boundary";
#[derive(Serialize,Deserialize)]
struct Payload { system:i64, epoch:i64, day:i64 }
fn id(row: &WindowRow, label: &str) -> String { format!("sovereignty:window:{}:{}:{}:{label}",row.system_id,row.ownership_epoch,row.day) }

pub(crate) async fn schedule(ex: &(impl Executor+?Sized), row: &WindowRow) -> Result<(),CallError> {
    let payload = serde_json::to_string(&Payload { system:row.system_id,epoch:row.ownership_epoch,day:row.day }).map_err(db_err)?;
    for (label,due_at) in [("end",row.ends_at),("start",row.starts_at)] {
        scheduler::schedule(ex,&Job { id:id(row,label),kind:KIND.into(),due_at,payload:payload.clone() }).await.map_err(db_err)?;
    }
    Ok(())
}
pub fn registration() -> scheduler::Registration { scheduler::register(KIND,handle) }
fn handle(db:Db,world:Arc<World>,job:Job) -> Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>> {
    Box::pin(async move {
        let payload:Payload = serde_json::from_str(&job.payload)?;
        let Some(window) = windows::read_day(&db,payload.system,payload.epoch,payload.day).await? else { return Ok(()); };
        let label = if job.due_at==window.starts_at { "start" } else if job.due_at==window.ends_at { "end" } else { anyhow::bail!("invalid vulnerability boundary deadline") };
        anyhow::ensure!(job.kind==KIND && job.id==id(&window,label),"invalid vulnerability boundary identity");
        let Some(hub) = structures::snapshots(&db,Some(payload.system),None).await?.into_iter().next().filter(|hub| hub.system.ownership_epoch==payload.epoch) else { return Ok(()); };
        let Some(target) = capture::for_system(&db,payload.system).await?.filter(|target| target.ownership_epoch==payload.epoch) else { return Ok(()); };
        crate::space::sovereignty::publish(&world,CommittedPublication {
            windows:vec![window],hubs:vec![HubPublication { system:hub.system.clone(),hub:Some(hub),capture:Some(target) }],..Default::default()
        });
        Ok(())
    })
}
