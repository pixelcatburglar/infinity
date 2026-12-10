//! Atomic integer infomorph extraction into the owner's real ship cargo.
//! Mirrors mercenaryDen.ExtractInfomorphsToShip. Loaded holds and structure
//! access fence movement, while the den condition transition fences damage.
//! Dependency loss freezes production, not ownership of existing stock.
use infinity_core::{consts::FLAG_CARGO,time::filetime_now};
use infinity_service::{call::{CallError,db_err,notify_error},identity::Identity};
use infinity_storage::dao::{mercenary_dens,characters::ship,items::{self,loading::ItemQuery}};
use crate::{db::outbox::{Outbox,dispatch_world},services::{combat::loaded::LoadedHolds,inventory::{holds,hold_storage}}};
use super::{model::Resources,authority::refused,production,recovery::Endpoint};
fn denied()->CallError {notify_error(infinity_core::messages::mercenary_dens::EXTRACTION_REFUSED)}
pub(crate) async fn extract(resources:Resources,identity:Identity,item:i64,flag:i32,quantity:i64)->Result<i64,CallError> {
    if quantity<=0||flag!=FLAG_CARGO||identity.station_id.is_some() {return Err(denied());}
    let ship_id=identity.ship_id.ok_or_else(denied)?;let system=identity.system_id.ok_or_else(denied)?;
    let expected=mercenary_dens::get(&resources.db,item).await.map_err(db_err)?.filter(|row|row.owner_id==identity.char_id&&row.system_id==system).ok_or_else(denied)?;
    let prepared=production::Prepared::prepare(&resources.db,&[system]).await?;
    let armed=LoadedHolds::arm(&resources.world,&[(system,ship_id)],denied()).await?;
    let _ships=resources.world.lock_ship(ship_id).await;
    let mut held=LoadedHolds::lock(&resources.world,armed,denied()).await?;
    let settlement=held.settlement();
    let _access=resources.world.reserve_structure_access(system,crate::space::access::Target::MercenaryDen(item),identity.char_id,ship_id,prepared.current.fitting_range_m).await?;
    let endpoint=Endpoint::acquire_held(&resources,&expected).await?;
    if endpoint.condition.stats.max[0]<=0.0||endpoint.condition.now[0]/endpoint.condition.stats.max[0]<=crate::space::mercenary_dens::EXTRACTION_SHIELD_THRESHOLD {return Err(denied());}
    let checkpoint=endpoint.checkpoint();let now=filetime_now();let world=resources.world.clone();
    held.may_execute();
    let result=resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (prepared,settlement,checkpoint,sde,identity)=(prepared.clone(),settlement.clone(),checkpoint.clone(),resources.sde.clone(),identity.clone());
        Box::pin(async move {
            prepared.fence(tx).await?;
            infinity_storage::dao::projects::admission::source(tx,&checkpoint.source_corporations(),&checkpoint.source_actors()).await.map_err(db_err)?;
            if !prepared.network().admit(tx,&[],&[identity.corp_id],&[identity.char_id]).await? {return Err(denied());}
            let network=prepared.prelock(tx).await?;
            let _parent=infinity_storage::dao::skyhooks::lock(tx,expected.skyhook_id).await.map_err(db_err)?;
            let current=ship::current(tx,identity.char_id).await.map_err(db_err)?.ok_or_else(denied)?;
            if current.station.is_some()||current.system!=Some(system)||current.ship!=Some(ship_id) {return Err(denied());}
            let before=mercenary_dens::lock(tx,item).await.map_err(db_err)?.ok_or_else(denied)?;
            if before.owner_id!=identity.char_id||before.system_id!=system||before.revision!=expected.revision||before.activation_at>now||before.reinforced_until.is_some() {return Err(denied());}
            settlement.lock_roots_in(tx).await?;settlement.settle_in(tx,outbox).await?;
            checkpoint.persist(tx,outbox).await?;
            let mut row=before.clone();let changed=production::settle_locked(tx,outbox,&mut row,now,&prepared).await?;
            if row.infomorphs<quantity {return Err(denied());}
            let Some((capacity,used,_))=hold_storage::capacity(tx,&sde,identity.char_id,ship_id,flag).await? else {return Err(denied());};
            holds::check(&sde,flag,prepared.current.infomorph_type,false,quantity,capacity,used)?;
            row.infomorphs-=quantity;
            let created=items::transfers::insert(tx,prepared.current.infomorph_type,identity.char_id,ship_id,flag,quantity).await.map_err(db_err)?;
            if !mercenary_dens::save(tx,&before,&row).await.map_err(db_err)? {return Err(refused());}row.revision+=1;
            settlement.refresh_cargo_on_commit(outbox);
            let actual=infinity_service::items::load_items(tx,&sde,ItemQuery::Id(created)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            infinity_service::items::notify_owner_item_change(outbox,&actual,identity.char_id,[(infinity_core::consts::IX_LOCATION_ID,marshal::Value::Int(infinity_core::consts::LOCATION_JUNKYARD))]);
            let projection=super::queries::project(tx,row.clone(),prepared.current.clone()).await?;
            super::notices::evolution(outbox,&projection)?;if changed {super::notices::definitions(outbox,&projection)?;}
            super::deadlines::schedule(tx,&row).await?;
            outbox.mercenary_den(row.clone(),prepared.current.clone());
            prepared.reconcile(network,tx,outbox,&sde).await?;
            Ok(row)
        })
    },|row,outbox|async move {dispatch_world(row,outbox,&world)}).await;
    if let Ok(row)=&result {
        if let Err(error)=endpoint.publish(row.clone()).await {tracing::warn!(?error,item,"committed mercenary den extraction publication failed");}
    }
    held.finish(&resources.db,&resources.world,result.map(|_|quantity),&[]).await
}
