//! Persistent reinforcement edges and real first-lethal den destruction.
//! Shared combat owns each hit, regeneration and remote repair. This module
//! runs only on lifecycle and SDE-throttled durable notification edges. Loss
//! commits stock, personal attribution, debris, workforce and notices together.
//! Official Revenant policy: one frozen coin determines whether the complete
//! stored infomorph stack drops; the other outcome is recorded as destroyed.
use std::sync::Arc;
use infinity_service::call::{CallError,db_err};
use infinity_storage::dao::{mercenary_dens,items::{inventory,parent_locks::{LockRequest,LockStrength}}};
use crate::{db::{Db,outbox::{Outbox,dispatch_world}},space::{World,combat::FirstLethalSnapshot}};
use super::{model::Resources,production,authority::refused};
/// Revenant expansion notes: one-half chance to drop the encrypted stock.
const STOCK_DROP_PROBABILITY:f64=0.5;

fn jitter(seconds:i64)->Result<i64,CallError> {
    let width=(seconds as u64)*2+1;
    let ceiling=u64::MAX-u64::MAX%width;
    loop {
        let mut bytes=[0u8;8];getrandom::fill(&mut bytes).map_err(|error|db_err(anyhow::anyhow!("mercenary den reinforcement entropy: {error}")))?;
        let value=u64::from_le_bytes(bytes);
        if value<ceiling {return Ok((value%width) as i64-seconds);}
    }
}
async fn names(ex:&(impl infinity_storage::Executor+?Sized),sde:&infinity_sde::Sde,character:Option<i64>)->Result<(String,String),CallError> {
    let Some(character)=character else {return Ok((String::new(),String::new()));};
    let Some(info)=infinity_storage::dao::corporations::roles::info(ex,character).await.map_err(db_err)? else {return Ok((String::new(),String::new()));};
    let corporation=match infinity_storage::dao::corporations::registry::corporation(ex,info.corporation_id).await.map_err(db_err)? {
        Some(corp)=>corp.name,
        None=>sde.npc_corporations.get(info.corporation_id).and_then(|corp|corp.name.clone()).unwrap_or_default(),
    };
    let alliance=if let Some(id)=info.alliance_id {infinity_storage::dao::alliances::alliance(ex,id).await.map_err(db_err)?.map(|row|row.name).unwrap_or_default()}else{String::new()};
    Ok((corporation,alliance))
}
/// Approved low-frequency durable emitAttack notification edge. The actor
/// samples HP and reserves its SDE cadence before deferring this transaction.
/// No condition write, calendar settlement or autonomous polling runs here.
pub(crate) async fn attack_notice(resources:Resources,item:i64,attacker:Option<i64>,fractions:[f64;3])->Result<(),CallError> {
    let world=resources.world.clone();
    resources.db.transaction(|tx,outbox:&mut Outbox| {
        let sde=resources.sde.clone();
        Box::pin(async move {
            let Some(row)=mercenary_dens::get(tx,item).await.map_err(db_err)? else {return Ok(());};
            let (corporation,alliance)=names(tx,&sde,attacker).await?;
            super::notices::attacked(tx,outbox,&sde,&row,fractions[0],fractions[1],fractions[2],attacker,&corporation,&alliance).await
        })
    },|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}
pub(crate) async fn transition(resources:Resources,item:i64,at:i64,attacker:Option<i64>,reinforce:bool,attacked:bool,response:bool)->Result<(),CallError> {
    let expected=mercenary_dens::get(&resources.db,item).await.map_err(db_err)?.ok_or_else(refused)?;
    let prepared=production::Prepared::prepare(&resources.db,&[expected.system_id]).await?;
    let until=if reinforce&&!expected.reinforced {Some(at+infinity_core::time::filetime_ticks_from_seconds(prepared.current.reinforcement_seconds+jitter(prepared.current.jitter_seconds)?))}else{None};
    let endpoint=super::recovery::Endpoint::acquire(&resources,&expected).await?;
    let fractions=std::array::from_fn::<_,3,_>(|i|if endpoint.condition.stats.max[i]>0.0 {(endpoint.condition.now[i]/endpoint.condition.stats.max[i]).clamp(0.0,1.0)}else{0.0});
    let checkpoint=endpoint.checkpoint();let world=resources.world.clone();
    let row=resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (prepared,sde,checkpoint)=(prepared.clone(),resources.sde.clone(),checkpoint.clone());
        Box::pin(async move {
            prepared.fence(tx).await?;
            infinity_storage::dao::projects::admission::source(tx,&checkpoint.source_corporations(),&checkpoint.source_actors()).await.map_err(db_err)?;
            if !prepared.network().admit(tx,&[],&[],&[]).await? {return Err(refused());}
            let network=prepared.prelock(tx).await?;
            let _parent=infinity_storage::dao::skyhooks::lock(tx,expected.skyhook_id).await.map_err(db_err)?;
            let before=mercenary_dens::lock(tx,item).await.map_err(db_err)?.ok_or_else(refused)?;
            checkpoint.persist(tx,outbox).await?;
            let mut row=before.clone();let changed=production::settle_locked(tx,outbox,&mut row,at,&prepared).await?;
            let (corporation,alliance)=names(tx,&sde,attacker).await?;
            if !row.reinforced {
                if let Some(until)=until {super::transitions::set_reinforced(&mut row,Some(until),at);super::notices::reinforced(tx,outbox,&sde,&row,at,attacker,&corporation,&alliance).await?;}
            }
            if attacked {super::notices::attacked(tx,outbox,&sde,&row,fractions[0],fractions[1],fractions[2],attacker,&corporation,&alliance).await?;}
            if !mercenary_dens::save(tx,&before,&row).await.map_err(db_err)? {return Err(refused());}row.revision+=1;
            let projection=super::queries::project(tx,row.clone(),prepared.current.clone()).await?;
            super::notices::evolution(outbox,&projection)?;if changed {super::notices::definitions(outbox,&projection)?;}
            outbox.mercenary_den(row.clone(),prepared.current.clone());
            super::deadlines::schedule(tx,&row).await?;prepared.reconcile(network,tx,outbox,&sde).await?;Ok(row)
        })
    },|row,outbox|async move {dispatch_world(row,outbox,&world)}).await?;
    if let Err(error)=endpoint.publish(row).await {tracing::warn!(?error,item,"committed mercenary den combat publication failed");}
    if response {resources.world.with(expected.system_id,move |s|s.launch_den_patrol(item)).await;}
    crate::scheduler::wake();Ok(())
}

/// Mark the response consumed only after real passive NPC bodies and their
/// shared spawn group exist. The caller enables aggressors after this commit.
pub(crate) async fn patrol_ready(resources:&Resources,item:i64)->Result<bool,CallError> {
    let Some(expected)=mercenary_dens::get(&resources.db,item).await.map_err(db_err)? else {return Ok(false);};
    let prepared=production::Prepared::prepare(&resources.db,&[expected.system_id]).await?;
    let now=infinity_core::time::filetime_now();let world=resources.world.clone();
    resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (prepared,sde)=(prepared.clone(),resources.sde.clone());
        Box::pin(async move {
            if !prepared.admit(tx,&[],&[],&[]).await? {return Err(refused());}
            let network=prepared.prelock(tx).await?;
            let _parent=infinity_storage::dao::skyhooks::lock(tx,expected.skyhook_id).await.map_err(db_err)?;
            let Some(before)=mercenary_dens::lock(tx,item).await.map_err(db_err)? else {return Ok(false);};
            if before.patrol_triggered {return Ok(false);}
            let mut row=before.clone();let changed=production::settle_locked(tx,outbox,&mut row,now,&prepared).await?;
            row.patrol_triggered=true;
            if !mercenary_dens::save(tx,&before,&row).await.map_err(db_err)? {return Err(refused());}row.revision+=1;
            let projection=super::queries::project(tx,row.clone(),prepared.current.clone()).await?;
            super::notices::evolution(outbox,&projection)?;if changed {super::notices::definitions(outbox,&projection)?;}
            outbox.mercenary_den(row.clone(),prepared.current.clone());super::deadlines::schedule(tx,&row).await?;
            prepared.reconcile(network,tx,outbox,&sde).await?;Ok(true)
        })
    },|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}

pub(crate) async fn settle_loss(db:Db,world:Arc<World>,system:i64,snapshot:Arc<FirstLethalSnapshot>)->Result<(),CallError> {
    let (item,token,generation)=(snapshot.item_id,snapshot.token,snapshot.generation);
    let result=async {
        let prepared=production::Prepared::prepare(&db,&[system]).await?;
        let _gate=world.lock_condition_snapshot(system).await.map_err(db_err)?;
        let (frame,expected_parent)=world.with(system,move |s| {
            (crate::space::snapshot::capture_fact_checkpoint(s),s.mercenary_den(item).map(|row|row.skyhook_id))
        }).await.ok_or_else(refused)?;
        let frame=frame.map_err(|error|db_err(anyhow::anyhow!("mercenary den lethal checkpoint: {error:?}")))?;
        let frozen=snapshot.clone();
        let result=db.transaction(|tx,outbox:&mut Outbox| {
            let (prepared,snapshot,frame,sde)=(prepared.clone(),frozen.clone(),frame.clone(),world.sde().clone());
            Box::pin(async move {
                prepared.fence(tx).await?;
                let corporations=crate::services::projects::progress::frame_corporations(frame.as_deref());
                let actors=crate::services::projects::progress::frame_actors(frame.as_deref());
                infinity_storage::dao::projects::admission::source(tx,&corporations,&actors).await.map_err(db_err)?;
                if !prepared.network().admit(tx,&[],&[],&[]).await? {return Err(refused());}
                let network=prepared.prelock(tx).await?;
                if let Some(parent)=expected_parent {let _parent=infinity_storage::dao::skyhooks::lock(tx,parent).await.map_err(db_err)?;}
                let Some(before)=mercenary_dens::lock(tx,item).await.map_err(db_err)? else {return Ok(None);};
                if before.system_id!=system {return Err(refused());}
                let written=crate::services::combat::checkpoint_conditions_in(tx,outbox,system,&[],frame.as_deref()).await?;
                let mut row=before.clone();production::settle_locked(tx,outbox,&mut row,snapshot.lethal_at,&prepared).await?;
                let _locks=infinity_service::items::custody::lock_items(tx,&sde,&[LockRequest{item_id:item,strength:LockStrength::Update}],&[]).await?;
                let report=crate::services::crimewatch::asset_report::Report::capture(&snapshot);
                let survived=crate::services::ship::loss::drops::dropped_units(row.production_seed as u64,snapshot.lethal_at as u64,1,STOCK_DROP_PROBABILITY);
                let dropped=row.infomorphs*survived;
                let lost=vec![crate::services::crimewatch::LostItem{type_id:prepared.current.infomorph_type,flag:infinity_core::consts::FLAG_CARGO,singleton:false,dropped,destroyed:row.infomorphs-dropped,contents:Vec::new()}];
                let killmail=report.write_in(tx,outbox,&sde,system,row.owner_id,item,row.type_id,&lost,snapshot.lethal_at).await?;
                let position=infinity_storage::dao::items::social::position(tx,item).await.map_err(db_err)?.ok_or_else(refused)?;
                let amounts=[(i64::from(prepared.current.infomorph_type),dropped)];
                let root=crate::services::inventory::persistent_debris::create_personal_drop(tx,&sde,
                    crate::services::inventory::persistent_debris::DropSource{item,corporation:snapshot.corp_id,system,type_id:row.type_id},row.owner_id,
                    [position.x,position.y,position.z],snapshot.lethal_at,&amounts,killmail,infinity_core::consts::mercenary_dens::TYPE_WRECK).await?;
                super::activities::close_den_in(tx,outbox,item,snapshot.lethal_at).await?;
                if !mercenary_dens::delete(tx,item,before.revision).await.map_err(db_err)? {return Err(refused());}
                inventory::delete(tx,item).await.map_err(db_err)?;
                super::notices::removed(outbox,row.owner_id,item);
                prepared.reconcile(network,tx,outbox,&sde).await?;Ok(Some((root,written)))
            })
        },|value,outbox|async {dispatch_world(value,outbox,&world)}).await?;
        let root=result.as_ref().map(|(root,_)|*root);
        world.with(system,move |s| {
            if let Some((_,written))=&result {if let Some(frame)=frame {frame.acknowledge(s,written);}}
            s.remove_mercenary_den(item);s.finalize_dying(item,token,generation);
        }).await;
        // The root is already committed. Publication failure cannot replay loss
        // or turn a completed destruction into a new reward opportunity.
        if let Some(root)=root {
            if let Err(error)=world.publish_persistent_debris(root).await {tracing::warn!(root,%error,"committed mercenary den wreck publication failed");}
        }
        crate::scheduler::wake();Ok(())
    }.await;
    if result.is_err() {world.with(system,move |s|s.restore_known_rollback(item,token,generation)).await;}
    result
}
