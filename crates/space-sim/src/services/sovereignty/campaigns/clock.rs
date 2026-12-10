//! Durable campaign start/growth jobs. Missed growth intervals are not replayed.
//! The job binds campaign identity; its locked row is the sole calendar authority.
use std::{future::Future,pin::Pin,sync::Arc};
use infinity_storage::{Executor,jobs::Job,dao::sovereignty::{campaigns as dao,nodes,systems}};
use infinity_service::call::{db_err,CallError};
use crate::{db::{Db,outbox::{dispatch_world,Outbox}},lua,scheduler,space::World};
use super::super::{Resources,CommittedPublication};
const KIND:&str="sovereignty.campaign";
pub(super) fn id(campaign:i64)->String {format!("sovereignty:campaign:{campaign}")}
pub fn registration()->scheduler::Registration {scheduler::register(KIND,handle)}
pub(super) async fn schedule(ex:&(impl Executor+?Sized),row:&dao::CampaignRow)->Result<(),CallError> {
    scheduler::schedule(ex,&Job {id:id(row.campaign_id),kind:KIND.into(),due_at:if row.state==0 {row.starts_at}else {row.next_spawn_at},payload:row.campaign_id.to_string()}).await.map(|_|()).map_err(db_err)
}
fn handle(db:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>> {
    Box::pin(async move {
        let campaign:i64=job.payload.parse()?;
        anyhow::ensure!(job.kind==KIND && job.id==id(campaign),"invalid campaign job");
        let resources=Resources {db,sde:world.sde().clone(),world};
        super::advance(&resources,campaign,infinity_core::time::filetime_now()).await.map_err(|e|anyhow::anyhow!("campaign deadline failed: {e:?}"))
    })
}
pub(crate) async fn advance(resources:&Resources,campaign:i64,now:i64)->Result<(),CallError> {
    loop {match advance_once(resources,campaign,now).await {Err(e) if super::super::is_stale(&e)=>continue,result=>return result}}
}
async fn advance_once(resources:&Resources,campaign:i64,now:i64)->Result<(),CallError> {
    let Some(expected)=dao::read(&resources.db,campaign).await.map_err(db_err)?.filter(|r|r.state<=1) else {return Ok(());};
    let pin=lua::retained_content(&expected.content_namespace,&expected.content_version)?;
    let rules=pin.campaign()?;
    if now<if expected.state==0 {expected.starts_at}else {expected.next_spawn_at} {return Ok(());}
    let existing=nodes::list(&resources.db,Some(campaign),None).await.map_err(db_err)?;
    let count=if expected.state==0 {rules.initial_nodes}else {1};
    let spawns=super::spawning::prepare(resources,&pin,&expected,&existing,count,expected.state==1)?;
    let growth=rules.growth_ticks;
    let limit=rules.total_limit;
    let frozen=Arc::new((expected,existing,spawns,resources.clone()));
    let world=resources.world.clone();
    resources.db.transaction(|tx,outbox:&mut Outbox| {
        let frozen=frozen.clone();
        Box::pin(async move {
            let (expected,existing,spawns,resources)=&*frozen;
            let system=systems::lock(tx,expected.source_system_id).await.map_err(db_err)?;
            let actual=dao::lock(tx,campaign).await.map_err(db_err)?.ok_or_else(super::super::stale_error)?;
            if actual.state>1 {return Ok(());}
            if actual!=*expected || nodes::list(tx,Some(campaign),None).await.map_err(db_err)?!=*existing {return Err(super::super::stale_error());}
            if system.hub_item_id!=Some(actual.source_item_id) || system.ownership_epoch!=actual.ownership_epoch || system.alliance_id!=Some(actual.defender_id) {
                super::cancel(tx,outbox,actual.source_item_id,now).await?;return Ok(());
            }
            let mut after=actual.clone();after.state=1;after.next_spawn_at=now+growth;
            let mut publications=super::spawning::apply(tx,resources,&mut after,spawns,now).await?;
            if actual.state==1 {after.target_nodes=(after.target_nodes+publications.len() as i64).min(limit);}
            if !dao::update(tx,&actual,&after).await.map_err(db_err)? {return Err(super::super::stale_error());}
            after.revision+=1;
            for publication in &mut publications {publication.campaign=after.clone();}
            if actual.state==0 {super::super::notifications::started(tx,outbox,&after).await?;}
            schedule(tx,&after).await?;
            outbox.sovereignty(CommittedPublication {nodes:publications,campaigns:vec![after],..Default::default()});
            Ok(())
        })
    },|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}
