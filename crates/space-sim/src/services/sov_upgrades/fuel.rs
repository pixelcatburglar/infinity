//! Hub fuel projection, ACL controls and real ship-inventory deposits.
//! Mirrors sovMgr fuel access methods and fuel/client/data_types. Shared snapshot
//! time is a display projection only: each fuel retains its independent exact debt.
use infinity_storage::{Executor,dao::{sov_upgrades as dao,sovereignty::{systems,structures},corporations::registry}};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use crate::db::outbox::{Outbox,dispatch_world};
use super::{model::{Resources,FuelSnapshot,FuelLevel},authority,simulation::State};
pub(crate) async fn add(resources:Resources,identity:Identity,hub:i64,item:i64,amount:i64)->Result<(),CallError>{super::operations::add(resources,identity,hub,item,amount).await}
pub(crate) async fn get(resources:Resources,identity:Identity,hub:i64)->Result<FuelSnapshot,CallError>{
    super::recovery::advance(&resources,hub).await?;
    let snapshot=authority::hub(&resources.db,hub).await?;
    let state=State::load(&resources.db,hub).await?;
    authority::fuel_access(&resources.db,identity,&snapshot,state.as_ref().and_then(|s|s.row.fuel_acl)).await?;
    Ok(match state {Some(state)=>FuelSnapshot{last_updated:state.row.settled_at,fuels:state.fuels.values().map(|f|FuelLevel{type_id:f.type_id,amount:f.amount,burned_per_hour:f.rate}).collect()},None=>FuelSnapshot{last_updated:infinity_core::time::filetime_now(),fuels:Vec::new()}})
}
async fn system_hub(ex:&(impl Executor+?Sized),system:i64)->Result<infinity_storage::dao::sovereignty::structures::HubRow,CallError>{
    structures::snapshots(ex,Some(system),None).await.map_err(db_err)?.into_iter().next().ok_or_else(authority::not_found)
}
pub(crate) async fn get_access_group(resources:Resources,identity:Identity,system:i64)->Result<Option<i64>,CallError>{
    let hub=system_hub(&resources.db,system).await?;authority::access(&resources.db,identity,&hub,false).await?;
    Ok(dao::read(&resources.db,hub.structure.item_id).await.map_err(db_err)?.and_then(|s|s.fuel_acl))
}
pub(crate) async fn set_access_group(resources:Resources,identity:Identity,system:i64,group:Option<i64>)->Result<(),CallError>{
    let expected=system_hub(&resources.db,system).await?;
    let pin=crate::lua::content_policy("sov_upgrades")?;
    let definitions=pin.sov_upgrades().cloned().ok_or_else(authority::refused)?;
    let _admission=crate::lua::admit_content(&pin)?;
    let _acl=infinity_social::access_groups::lock().await;
    let now=infinity_core::time::filetime_now();let world=resources.world.clone();
    resources.db.transaction(|tx,_outbox:&mut Outbox|{let expected=expected.clone();let definitions=definitions.clone();Box::pin(async move{
        if !registry::lock_admission(tx,&[],&[expected.owner_id],&[identity.char_id]).await.map_err(db_err)?{return Err(authority::refused());}
        systems::lock(tx,system).await.map_err(db_err)?;
        let hub=system_hub(tx,system).await?;if hub!=expected{return Err(authority::refused());}
        authority::access(tx,identity,&hub,true).await?;
        crate::services::skyhooks::authority::acl(tx,identity.char_id,group).await?;
        dao::initialize(tx,hub.structure.item_id,hub.system.ownership_epoch,now,&definitions.version).await.map_err(db_err)?;
        let mut row=dao::read(tx,hub.structure.item_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        let revision=row.effects_revision;row.fuel_acl=group;
        if !dao::save(tx,&row,revision).await.map_err(db_err)?{return Err(authority::refused());}Ok(())
    })},|value,outbox|async move{dispatch_world(value,outbox,&world)}).await
}
pub(crate) async fn is_on_local_access_group(resources:Resources,identity:Identity)->Result<bool,CallError>{
    let location=infinity_storage::dao::characters::ship::current(&resources.db,identity.char_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let Some(system)=location.system else{return Ok(false)};
    let Some(hub)=structures::snapshots(&resources.db,Some(system),None).await.map_err(db_err)?.into_iter().next()else{return Ok(false)};
    let group=dao::read(&resources.db,hub.structure.item_id).await.map_err(db_err)?.and_then(|s|s.fuel_acl);
    match authority::fuel_access(&resources.db,identity,&hub,group).await {Ok(())=>Ok(true),Err(CallError::User{..})=>Ok(false),Err(error)=>Err(error)}
}
