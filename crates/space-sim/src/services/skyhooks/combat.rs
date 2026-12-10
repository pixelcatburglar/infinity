//! Real skyhook destruction, shared by combat death and lawful cleanup.
//! Uses the ordinary resident combat snapshot, canonical kill report writer,
//! positioned wreck/container inventory, loot rights and durable debris expiry.
//! Damage cycles never call this service; only irreversible lifecycle endpoints do.
use std::sync::Arc;
use infinity_storage::{Executor,dao::{items::{inventory,parent_locks::{LockRequest,LockStrength}},skyhooks::{self,SkyhookRow}}};
use infinity_service::call::{CallError,db_err};
use infinity_core::consts::FILETIME_SECOND;
use infinity_sde::space_components::skyhooks::TYPE_SKYHOOK;
use crate::{db::outbox::{Outbox,dispatch_world},space::{World,combat::FirstLethalSnapshot}};
use super::{model::Resources,authority,production,notices};

#[derive(Clone,Copy)]
pub(crate) struct Attack {pub character:Option<i64>,pub corporation:Option<i64>,pub alliance:Option<i64>}

pub(crate) async fn destroy_in<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,resources:&Resources,before:&SkyhookRow,now:i64,_actor:Option<i64>)->Result<(),CallError> {
    destroy_with_report(ex,outbox,resources,before,now,None).await.map(|_|())
}
async fn destroy_with_report<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,resources:&Resources,before:&SkyhookRow,now:i64,killmail:Option<i64>)->Result<i64,CallError> {
    let mut row=before.clone();
    let definitions=production::current()?;
    production::settle_in(ex,&mut row,now,&definitions).await?;
    let mut roots=vec![row.item_id];roots.extend(row.silo_id);roots.sort_unstable();
    let requests:Vec<_>=roots.iter().map(|&item_id|LockRequest{item_id,strength:LockStrength::Update}).collect();
    let _locked=infinity_service::items::custody::lock_items(ex,&resources.sde,&requests,&[]).await?;
    let stocks=skyhooks::stocks(ex,row.item_id).await.map_err(db_err)?;
    let amounts:Vec<_>=stocks.iter().map(|s|(s.type_id,s.secure+s.surplus)).collect();
    let root=crate::services::inventory::persistent_debris::create_drop(ex,&resources.sde,crate::services::inventory::persistent_debris::DropSource{item:row.item_id,corporation:row.corporation_id,system:row.system_id,type_id:TYPE_SKYHOOK},[row.x,row.y,row.z],now,&amounts,true,killmail).await?;
    for item in roots {inventory::delete(ex,item).await.map_err(db_err)?;}
    row.active=false;row.state="destroyed".into();
    super::deadlines::cancel(ex,row.item_id).await?;
    notices::event(ex,outbox,&resources.sde,&row,notices::DESTROYED,serde_json::json!({})).await?;
    notices::changed_with_definitions(ex,outbox,&row,false,&definitions).await?;
    Ok(root)
}
/// The combat terminal carries the actual first-lethal generation and report.
pub(crate) async fn settle_loss(db:crate::db::Db,world:Arc<World>,system:i64,snapshot:Arc<FirstLethalSnapshot>)->Result<(),CallError> {
    let (item,token,generation)=(snapshot.item_id,snapshot.token,snapshot.generation);
    let result=async {
    let resources=Resources{db:db.clone(),sde:world.sde().clone(),world:world.clone()};
    let (_definitions,_admission)=production::mechanical_current()?;
    let network=crate::services::workforce::network::Prepared::prepare(&db,&[system]).await?;
    let den=crate::services::mercenary_dens::production::prepare_system(&db,system).await?;
    let _gate=world.lock_condition_snapshot(system).await.map_err(db_err)?;
    let frame=world.with(system,|s|crate::space::snapshot::capture_fact_checkpoint(s)).await
        .ok_or_else(authority::refused)?.map_err(|error|db_err(anyhow::anyhow!("skyhook lethal checkpoint: {error:?}")))?;
    let snapshot_for_tx=snapshot.clone();
    let result=db.transaction(|tx,outbox:&mut Outbox| {
        let (snapshot,resources,frame)=(snapshot_for_tx.clone(),resources.clone(),frame.clone());
        let network=network.clone();let definitions=_definitions.clone();
        let den=den.clone();
        Box::pin(async move {
            if let Some(den)=&den {den.fence(tx).await?;}
            let corporations=crate::services::projects::progress::frame_corporations(frame.as_deref());
            let actors=crate::services::projects::progress::frame_actors(frame.as_deref());
            infinity_storage::dao::projects::admission::source(tx,&corporations,&actors).await.map_err(db_err)?;
            if !network.admit(tx,&[],&[],&[]).await? {return Err(authority::refused());}
            let workforce=network.prelock(tx).await?;
            let row=skyhooks::lock(tx,snapshot.item_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
            if let Some(den)=&den {crate::services::mercenary_dens::transitions::dependency(tx,outbox,row.item_id,false,true,snapshot.lethal_at,den).await?;}
            let written=crate::services::combat::checkpoint_conditions_in(tx,outbox,system,&[],frame.as_deref()).await?;
            let report=crate::services::crimewatch::asset_report::Report::capture(&snapshot);
            let killmail=report.write_in(tx,outbox,&resources.sde,system,row.corporation_id,row.item_id,TYPE_SKYHOOK,&Vec::new(),snapshot.lethal_at).await?;
            let root=destroy_with_report(tx,outbox,&resources,&row,snapshot.lethal_at,Some(killmail)).await?;
            workforce.reconcile(tx,outbox,&resources.sde,&definitions).await?;
            Ok((row,root,written))
        })
    },|value,outbox|async {dispatch_world(value,outbox,&world)}).await;
    match result {
        Ok((row,root,written))=>{
            let (item,token,generation)=(row.item_id,snapshot.token,snapshot.generation);
            world.with(system,move |s| {
                if let Some(frame)=frame {frame.acknowledge(s,&written);}
                s.remove_skyhook(item);
                s.finalize_dying(item,token,generation);
            }).await;
            world.publish_persistent_debris(root).await.map_err(db_err)?;
            crate::scheduler::wake();Ok(())
        }
        Err(error)=>Err(error),
    }
    }.await;
    if result.is_err() {
        world.with(system,move |s|s.restore_known_rollback(item,token,generation)).await;
    }
    result
}
/// Persist only a combat lifecycle edge; ordinary repeated damage remains actor-owned.
pub(crate) async fn transition(resources:Resources,item:i64,state:String,last_hit:i64,attack:Attack)->Result<(),CallError> {
    let (definitions,_admission)=production::mechanical_current()?;
    let settings=skyhooks::settings::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let expected=skyhooks::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let endpoint=super::recovery::Endpoint::acquire(&resources,&expected).await?;
    let fractions=std::array::from_fn::<_,3,_>(|i|if endpoint.condition.stats.max[i]>0.0 {(endpoint.condition.now[i]/endpoint.condition.stats.max[i]).clamp(0.0,1.0)}else{0.0});
    let [shield,armor,hull]=fractions;
    let last_hit=endpoint.last_hit.unwrap_or(last_hit);
    let checkpoint=endpoint.checkpoint();
    let world=resources.world.clone();
    let row=resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (definitions,state,sde,checkpoint)=(definitions.clone(),state.clone(),resources.sde.clone(),checkpoint.clone());
        Box::pin(async move {
            infinity_storage::dao::projects::admission::source(tx,&checkpoint.source_corporations(),&checkpoint.source_actors()).await.map_err(db_err)?;
            let before=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
            if before.revision!=expected.revision {return Err(authority::refused());}
            checkpoint.persist(tx,outbox,false,last_hit).await?;
            let mut row=before.clone();
            let changed=production::settle_in(tx,&mut row,last_hit,&definitions).await?;
            row.state=state;row.shield=shield;row.armor=armor;row.hull=hull;
            if row.state=="armor_reinforce" {
                let earliest=last_hit+super::deadlines::REINFORCE_SECONDS*FILETIME_SECOND;
                let day=infinity_core::time::filetime_day_start(earliest);
                let preferred=day+settings.reinforce_hour*infinity_core::consts::FILETIME_HOUR;
                row.reinforced_until=Some(if preferred<earliest {preferred+infinity_core::consts::FILETIME_DAY}else{preferred});row.repair_at=None;
                notices::event(tx,outbox,&sde,&row,notices::LOST_SHIELD,serde_json::json!({"timeLeft":row.reinforced_until.unwrap_or(earliest)-last_hit,"timestamp":row.reinforced_until,"vulnerableTime":row.reinforced_until})).await?;
            } else {row.repair_at=Some(last_hit+super::deadlines::REPAIR_SECONDS*FILETIME_SECOND);}
            let corporation=attack.corporation.ok_or_else(authority::refused)?;
            let corp_name=match infinity_storage::dao::corporations::registry::corporation(tx,corporation).await.map_err(db_err)? {
                Some(corp)=>corp.name,
                None=>sde.npc_corporations.get(corporation).and_then(|corp|corp.name.clone()).ok_or_else(authority::refused)?,
            };
            let mut extra=serde_json::json!({"shieldPercentage":shield*100.0,"armorPercentage":armor*100.0,"hullPercentage":hull*100.0,
                "charID":attack.character,"corpName":corp_name,"corpLinkData":["showinfo",infinity_core::consts::TYPE_CORPORATION,corporation],"allianceID":attack.alliance});
            if let Some(alliance)=attack.alliance {
                let name=infinity_storage::dao::alliances::alliance(tx,alliance).await.map_err(db_err)?.ok_or_else(authority::refused)?.name;
                extra["allianceName"]=serde_json::Value::String(name);
                extra["allianceLinkData"]=serde_json::json!(["showinfo",infinity_core::consts::TYPE_ALLIANCE,alliance]);
            }
            notices::event(tx,outbox,&sde,&row,notices::UNDER_ATTACK,extra).await?;
            if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
            row.revision+=1;super::deadlines::schedule(tx,&row).await?;notices::changed(tx,outbox,&row,changed).await?;Ok(row)
        })
    },|row,outbox|async move {dispatch_world(row,outbox,&world)}).await?;
    endpoint.publish(row).await?;crate::scheduler::wake();Ok(())
}
