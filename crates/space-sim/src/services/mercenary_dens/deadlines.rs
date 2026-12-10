//! Durable activation, production, evolution and reinforcement calendar edges.
//! Mirrors mercenaryDen timers. These low-frequency economic/lifecycle jobs
//! intentionally use database transactions; shots, actor ticks and repairs do
//! not. A job settles retained phases without rerolling completed ordinals.
use std::{sync::Arc,future::Future,pin::Pin};
use infinity_storage::{Executor,jobs::Job,dao::{mercenary_dens::{self,Row},skyhooks}};
use infinity_service::call::{CallError,db_err};
use crate::{db::{Db,outbox::{Outbox,dispatch_world}},space::World,scheduler};
use super::{model::Resources,production,authority::refused};
const KIND:&str="mercenary_den.deadline";
pub(crate) fn registration()->scheduler::Registration {scheduler::register(KIND,handle)}
fn id(item:i64,due:i64)->String {format!("{KIND}:{item}:{due}")}
fn due(row:&Row,policy:&crate::lua::content::mercenary_dens::Policy)->Option<i64> {
    let mut candidates=vec![];
    if row.production_at<row.activation_at {candidates.push(row.activation_at);}
    if let Some(until)=row.reinforced_until {candidates.push(until);}
    if row.enabled&&!row.orphaned {
        if row.production_paused_at.is_none() {candidates.push(row.production_at+infinity_core::time::filetime_ticks_from_seconds(policy.production_seconds)-row.production_remainder);}
        if row.evolution_paused_at.is_none() {
            let maximum=policy.stages.last().map_or(0,|stage|stage.maximum);
            if row.development<maximum {candidates.push(row.development_at+infinity_core::time::filetime_ticks_from_seconds(policy.evolution_seconds)-row.development_remainder);}
            if row.anarchy<maximum {candidates.push(row.anarchy_at+infinity_core::time::filetime_ticks_from_seconds(policy.evolution_seconds)-row.anarchy_remainder);}
        }
    }
    candidates.into_iter().min()
}
pub(crate) async fn schedule(ex:&(impl Executor+?Sized),row:&Row)->Result<(),CallError> {
    let policy=crate::lua::retained_mercenary_dens(&row.content_version)?;
    schedule_with_policy(ex,row,&policy).await
}
pub(crate) async fn schedule_with_policy(ex:&(impl Executor+?Sized),row:&Row,policy:&crate::lua::content::mercenary_dens::Policy)->Result<(),CallError> {
    if let Some(due_at)=due(row,policy) {
        scheduler::schedule(ex,&Job{id:id(row.item_id,due_at),kind:KIND.into(),due_at,payload:serde_json::json!({"item":row.item_id,"due":due_at}).to_string()}).await.map_err(db_err)?;
    }
    super::activities::schedule(ex,row).await
}
fn handle(db:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>> {
    Box::pin(async move {
        let payload:serde_json::Value=serde_json::from_str(&job.payload)?;
        let item=payload.get("item").and_then(serde_json::Value::as_i64).ok_or_else(||anyhow::anyhow!("missing mercenary den deadline item"))?;
        let due=payload.get("due").and_then(serde_json::Value::as_i64).ok_or_else(||anyhow::anyhow!("missing mercenary den deadline time"))?;
        if job.kind!=KIND||job.id!=id(item,due)||job.due_at!=due {anyhow::bail!("invalid mercenary den deadline identity");}
        let Some(row)=mercenary_dens::get(&db,item).await? else {return Ok(());};
        let policy=crate::lua::retained_mercenary_dens(&row.content_version).map_err(|error|anyhow::anyhow!("mercenary den deadline policy: {error:?}"))?;
        if self::due(&row,&policy)!=Some(due) {return Ok(());}
        let resources=Resources{db,sde:world.sde().clone(),world};
        advance(&resources,item,infinity_core::time::filetime_now()).await.map_err(|error|anyhow::anyhow!("mercenary den deadline: {error:?}"))
    })
}
pub(crate) async fn advance(resources:&Resources,item:i64,now:i64)->Result<(),CallError> {
    let Some(expected)=mercenary_dens::get(&resources.db,item).await.map_err(db_err)? else {return Ok(());};
    let prepared=production::Prepared::prepare(&resources.db,&[expected.system_id]).await?;
    let world=resources.world.clone();
    resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (prepared,sde)=(prepared.clone(),resources.sde.clone());
        Box::pin(async move {
            if !prepared.admit(tx,&[],&[],&[]).await? {return Err(refused());}
            let network=prepared.prelock(tx).await?;
            let _parent=skyhooks::lock(tx,expected.skyhook_id).await.map_err(db_err)?;
            let Some(before)=mercenary_dens::lock(tx,item).await.map_err(db_err)? else {return Ok(());};
            let mut row=before.clone();
            let changed=production::settle_locked(tx,outbox,&mut row,now,&prepared).await?;
            if !mercenary_dens::save(tx,&before,&row).await.map_err(db_err)? {return Err(refused());}row.revision+=1;
            super::activities::advance_in(tx,outbox,&row,now).await?;
            let projection=super::queries::project(tx,row.clone(),prepared.current.clone()).await?;
            super::notices::evolution(outbox,&projection)?;if changed {super::notices::definitions(outbox,&projection)?;}
            outbox.mercenary_den(row.clone(),prepared.current.clone());schedule(tx,&row).await?;
            prepared.reconcile(network,tx,outbox,&sde).await?;Ok(())
        })
    },|value,outbox|async move {dispatch_world(value,outbox,&world)}).await?;
    scheduler::wake();Ok(())
}
