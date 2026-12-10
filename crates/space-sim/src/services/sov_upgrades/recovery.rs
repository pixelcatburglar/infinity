//! Recovery reads and calendar catch-up use the existing workforce closure.
//! Actor load receives a frozen, epoch-checked source; it never loads Lua or SQL
//! from a periodic timer. No independent repair worker is created.
use infinity_storage::{Executor,dao::sov_upgrades as dao};
use infinity_service::call::{CallError,db_err};
use crate::{db::{Db,outbox::{Outbox,dispatch_world}},services::workforce::network::Prepared};
use super::{model::{Resources,UpgradeEffectsSnapshot,ONLINE},authority,simulation::State};
pub(crate) async fn advance(resources:&Resources,hub:i64)->Result<(),CallError> {
    if dao::read(&resources.db,hub).await.map_err(db_err)?.is_none(){return Ok(());}
    let expected=authority::hub(&resources.db,hub).await?;
    let prepared=Prepared::prepare(&resources.db,&[expected.system.system_id]).await?;
    let definitions=crate::services::skyhooks::production::current()?;
    let world=resources.world.clone();
    resources.db.transaction(|tx,outbox:&mut Outbox| {let prepared=prepared.clone();let definitions=definitions.clone();let sde=resources.sde.clone();Box::pin(async move {
        if !prepared.admit(tx,&[],&[],&[]).await? {return Err(authority::refused());}
        let locked=prepared.prelock(tx).await?;
        locked.reconcile(tx,outbox,&sde,&definitions).await
    })},|value,outbox|async move {let result=dispatch_world(value,outbox,&world);crate::scheduler::wake();result}).await
}
pub(crate) async fn snapshot(ex:&(impl Executor+?Sized),hub:i64)->Result<Option<UpgradeEffectsSnapshot>,CallError> {
    let Some(state)=State::load(ex,hub).await? else{return Ok(None)};
    let hub=authority::hub(ex,hub).await?;
    if state.row.epoch!=hub.system.ownership_epoch {return Err(authority::refused());}
    let online=if state.row.frozen {Vec::new()}else{state.upgrades.iter().filter(|u|u.power_state==ONLINE).map(|u|u.type_id).collect()};
    Ok(Some(UpgradeEffectsSnapshot{hub:state.row.hub,system:hub.system.system_id,epoch:state.row.epoch,effects_revision:state.row.effects_revision,definitions:state.definitions,online,site_clocks:dao::sites::list(ex,state.row.hub).await.map_err(db_err)?}))
}
pub(crate) async fn for_system(db:&Db,world:&crate::space::World,system:i64)->Result<Option<UpgradeEffectsSnapshot>,CallError> {
    let hubs=infinity_storage::dao::sovereignty::structures::snapshots(db,Some(system),None).await.map_err(db_err)?;
    let Some(hub)=hubs.into_iter().next()else{return Ok(None)};
    if dao::read(db,hub.structure.item_id).await.map_err(db_err)?.is_none(){return Ok(None);}
    let prepared=Prepared::prepare(db,&[system]).await?;
    let definitions=crate::services::skyhooks::production::current()?;
    db.transaction(|tx,outbox:&mut Outbox|{let prepared=prepared.clone();let definitions=definitions.clone();let sde=world.sde().clone();Box::pin(async move{
        if !prepared.admit(tx,&[],&[],&[]).await? {return Err(authority::refused());}
        prepared.prelock(tx).await?.reconcile(tx,outbox,&sde,&definitions).await?;
        snapshot(tx,hub.structure.item_id).await
    })},|snapshot,outbox|async move {
        let result=dispatch_world(snapshot,outbox,world);crate::scheduler::wake();result
    }).await
}
