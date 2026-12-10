//! Bounded generation, expiration and restart-safe instance cleanup jobs.
//! Uses frozen activity rows and the shared scheduler; never polls combat.
use std::{sync::Arc,future::Future,pin::Pin};
use infinity_service::call::{CallError,db_err};
use infinity_storage::{Executor,jobs::Job,dao::{mercenary_den_activities as dao,mercenary_dens}};
use crate::{db::{Db,outbox::{Outbox,dispatch_world}},space::World,scheduler};
use super::{project,notices};
use infinity_core::time::filetime_ticks_from_seconds as ticks;
const KIND:&str="mercenary_den.activities";
pub(crate) fn registration()->scheduler::Registration {scheduler::register(KIND,handle)}
pub(super) async fn job(ex:&(impl Executor+?Sized),den:i64,at:i64,cleanup:Option<&str>)->Result<(),CallError> {
    let id=format!("{KIND}:{den}:{at}:{}",cleanup.unwrap_or("calendar"));
    scheduler::schedule(ex,&Job{id,kind:KIND.into(),due_at:at,payload:serde_json::json!({"den":den,"cleanup":cleanup}).to_string()}).await.map_err(db_err)?;Ok(())
}
pub(crate) async fn schedule(ex:&(impl Executor+?Sized),row:&mercenary_dens::Row)->Result<(),CallError> {
    let policy=crate::lua::current_mercenary_activities()?;
    let clock=dao::clock(ex,row.item_id,row.activation_at+ticks(policy.generation_seconds)).await.map_err(db_err)?;
    job(ex,row.item_id,clock.next_at,None).await
}
pub(super) async fn close_row<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,row:&dao::Row,at:i64,status:&str)->Result<(),CallError> {
    if !dao::terminal(ex,&row.id,status,at,[0;3]).await.map_err(db_err)? {return Ok(());}
    let activity=project(row)?;
    crate::services::exploration::dungeons::instances::expire_in(ex,activity.id,at).await?;
    notices::removed(outbox,row.owner_id,row.den_id,activity.id)?;
    job(ex,row.den_id,at,Some(&row.id)).await
}
pub(crate) async fn close_den_in<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,den:i64,at:i64)->Result<(),CallError> {
    for row in dao::list(ex,den).await.map_err(db_err)? {close_row(ex,outbox,&row,at,"cancelled").await?;}
    for row in dao::started_unexpired(ex,den,at).await.map_err(db_err)? {
        crate::services::exploration::dungeons::instances::expire_in(ex,project(&row)?.id,at).await?;
        job(ex,den,at,Some(&row.id)).await?;
    }
    Ok(())
}
pub(crate) async fn advance_in<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,den:&mercenary_dens::Row,now:i64)->Result<i64,CallError> {
    let policy=crate::lua::current_mercenary_activities()?;
    let period=ticks(policy.generation_seconds);
    let lifetime=ticks(policy.expiry_seconds);
    let mut clock=dao::clock(ex,den.item_id,den.activation_at+period).await.map_err(db_err)?;
    let rows=dao::list(ex,den.item_id).await.map_err(db_err)?;
    let mut count=0;
    for row in rows {if row.expires_at<=now {close_row(ex,outbox,&row,now,"expired").await?;}else{count+=1;}}
    if clock.next_at<=now {
        let elapsed=(now-clock.next_at)/period+1;
        // Skip old ordinals in O(1); only still-live offers that fit may be born.
        let candidates=elapsed.min(policy.capacity).min((lifetime-1)/period+1);
        let skip=elapsed-candidates;
        clock.next_at+=skip*period;clock.ordinal+=skip;
        for _ in 0..candidates {
            let generated=clock.next_at;
            if den.enabled&&!den.orphaned&&count<policy.capacity&&generated+lifetime>now {
                let template=&policy.templates[(clock.ordinal%policy.templates.len() as i64) as usize];
                let mut id=[0;infinity_core::consts::UUID_LEN];getrandom::fill(&mut id).map_err(|e|db_err(anyhow::anyhow!("activity UUID entropy: {e}")))?;
                let row=dao::Row{id:infinity_content::uuid_text::format(&id),den_id:den.item_id,owner_id:den.owner_id,system_id:den.system_id,template_id:template.dungeon_id,name_id:template.name_id,description_id:template.description_id,content_version:policy.version.clone(),reward_version:policy.reward_version.clone(),development_impact:policy.development_impact,anarchy_impact:policy.anarchy_impact,infomorph_bonus:policy.infomorph_bonus,generated_at:generated,expires_at:generated+lifetime,started_at:None,completed_at:None,status:"offered".into(),development_delta:0,anarchy_delta:0,infomorph_delta:0,generation_ordinal:clock.ordinal};
                if !dao::insert(ex,&row).await.map_err(db_err)? {return Err(super::authority::refused());}
                notices::added(outbox,&project(&row)?)?;count+=1;
            }
            clock.next_at+=period;clock.ordinal+=1;
        }
        dao::save_clock(ex,&clock).await.map_err(db_err)?;
    }
    if !den.orphaned {
        let expiry=dao::list(ex,den.item_id).await.map_err(db_err)?.iter().map(|r|r.expires_at).min();
        job(ex,den.item_id,expiry.map_or(clock.next_at,|expiry|expiry.min(clock.next_at)),None).await?;
    }
    Ok(clock.next_at)
}
fn handle(db:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>> {
    Box::pin(async move {
        let payload:serde_json::Value=serde_json::from_str(&job.payload)?;
        let den=payload.get("den").and_then(|v|v.as_i64()).ok_or_else(||anyhow::anyhow!("missing activity den"))?;
        if let Some(id)=payload.get("cleanup").and_then(|v|v.as_str()) {
            let uuid=infinity_content::uuid_text::parse(id,infinity_content::uuid_text::Case::Lowercase).ok_or_else(||anyhow::anyhow!("invalid cleanup activity UUID"))?;
            let publish=world.clone();
            db.transaction(|tx,_outbox:&mut Outbox|Box::pin(async move {
                crate::services::exploration::dungeons::instances::expire_in(tx,uuid,infinity_core::time::filetime_now()).await
            }),|instance,outbox|async move {
                let instance=dispatch_world(instance,outbox,&publish)?;
                if let Some(instance)=instance {crate::services::exploration::dungeons::instances::publish_expired(&publish,instance).await?;}
                Ok(())
            }).await.map_err(|e:CallError|anyhow::anyhow!("instance cleanup: {e:?}"))?;
            return Ok(());
        }
        let now=infinity_core::time::filetime_now();let publish=world.clone();
        db.transaction(|tx,outbox:&mut Outbox|Box::pin(async move {
            if let Some(row)=mercenary_dens::lock(tx,den).await.map_err(db_err)? {advance_in(tx,outbox,&row,now).await?;}
            Ok(())
        }),|value,outbox|async move {dispatch_world(value,outbox,&publish)}).await.map_err(|e:CallError|anyhow::anyhow!("activity calendar: {e:?}"))?;
        scheduler::wake();Ok(())
    })
}
