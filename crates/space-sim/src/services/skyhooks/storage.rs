//! ACL-authorized secure stock extraction into the pilot's real ship hold.
//! Mirrors orbitalSkyhook.ExtractReagentsToShip. Surplus is never inventory;
//! theft owns its separate real drop. Uses the shared hold/cargo settlement path.
use infinity_storage::dao::{skyhooks,characters::ship,corporations::registry,items::{self,loading::ItemQuery}};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use crate::{db::outbox::{Outbox,dispatch_world},services::{combat::loaded::LoadedHolds,inventory::{holds,hold_storage}}};
use super::{model::{Resources,Projection},authority,production};
pub(crate) async fn extract(resources:Resources,identity:Identity,item:i64,flag:i32,quantity:i64)->Result<i64,CallError> {
    if quantity<=0 || !matches!(flag,infinity_core::consts::FLAG_CARGO|infinity_core::consts::FLAG_COLONY_RESOURCES_HOLD) {return Err(authority::refused());}
    let ship_id=identity.ship_id.ok_or_else(authority::refused)?;
    let system_id=identity.system_id.ok_or_else(authority::refused)?;
    if identity.station_id.is_some() {return Err(authority::refused());}
    let (current,_admission)=production::admitted_current()?;
    let armed=LoadedHolds::arm(&resources.world,&[(system_id,ship_id)],authority::refused()).await?;
    let _ships=resources.world.lock_ships(&[ship_id]).await;
    let _acl=infinity_social::access_groups::lock().await;
    let mut held=LoadedHolds::lock(&resources.world,armed,authority::refused()).await?;
    let settlement=held.settlement();
    let _space_access=resources.world.reserve_structure_access(system_id,crate::space::access::Target::Skyhook(item),identity.char_id,ship_id,infinity_core::consts::DRONE_SCOOP_RANGE).await?;
    held.may_execute();
    let world=resources.world.clone();let sde=resources.sde.clone();
    let now=infinity_core::time::filetime_now();
    let result=resources.db.transaction(move |tx,outbox:&mut Outbox| {let settlement=settlement.clone();let current=current.clone();let sde=sde.clone();Box::pin(async move {
        if !registry::lock_admission(tx,&[],&[identity.corp_id],&[identity.char_id]).await.map_err(db_err)? {return Err(authority::refused());}
        let location=ship::current(tx,identity.char_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        if location.station.is_some() || location.system!=Some(system_id) || location.ship!=Some(ship_id) {return Err(authority::refused());}
        settlement.lock_roots_in(tx).await?;
        settlement.settle_in(tx,outbox).await?;
        let before=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        if before.system_id!=system_id || !before.active || !authority::authorised(tx,identity.char_id,&before).await? {return Err(authority::refused());}
        let mut row=before.clone();let changed=production::settle_in(tx,&mut row,now,&current).await?;
        let mut stock=skyhooks::stocks(tx,item).await.map_err(db_err)?.into_iter().find(|stock|stock.secure>0).ok_or_else(authority::refused)?;
        let amount=quantity.min(stock.secure);
        let type_id=i32::try_from(stock.type_id).map_err(db_err)?;
        let Some((capacity,used,_hull))=hold_storage::capacity(tx,&sde,identity.char_id,ship_id,flag).await? else {return Err(authority::refused());};
        holds::check(&sde,flag,type_id,false,amount,capacity,used)?;
        stock.secure-=amount;
        skyhooks::save_stock(tx,&stock).await.map_err(db_err)?;
        let created=items::transfers::insert(tx,type_id,identity.char_id,ship_id,flag,amount).await.map_err(db_err)?;
        if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
        row.revision+=1;
        if infinity_service::inventory::is_cycle_cargo_flag(flag) {settlement.refresh_cargo_on_commit(outbox);}
        let actual=infinity_service::items::load_items(tx,&sde,ItemQuery::Id(created)).await.map_err(db_err)?.into_iter().next().ok_or_else(authority::refused)?;
        infinity_service::items::notify_owner_item_change(outbox,&actual,identity.char_id,[(infinity_core::consts::IX_LOCATION_ID,marshal::Value::Int(infinity_core::consts::LOCATION_JUNKYARD))]);
        super::notices::changed(tx,outbox,&row,changed).await?;
        Ok(amount)
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await;
    held.finish(&resources.db,&resources.world,result,&[]).await
}
/// Exact GM inventory replacement fields from the skyhook admin descriptor.
#[derive(Clone)]
pub(crate) struct ReagentChange {pub type_id:i32,pub secured:i64,pub unsecured:i64,pub last_cycle:i64}
pub(crate) async fn modify(resources:Resources,identity:Identity,item:i64,changes:Vec<ReagentChange>)->Result<Projection,CallError> {
    let (current,_admission)=production::admitted_current()?;
    let now=infinity_core::time::filetime_now();
    let world=resources.world.clone();
    resources.db.transaction(move |tx,outbox:&mut Outbox| {let current=current.clone();let changes=changes.clone();Box::pin(async move {
        super::authority::gm(tx,identity.char_id).await?;
        let before=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::not_found)?;
        let mut row=before.clone();let changed=production::settle_in(tx,&mut row,now,&current).await?;
        let planet=current.resources.planets.iter().find(|planet|planet.planet==row.planet_id).ok_or_else(authority::refused)?;
        let mut seen=std::collections::BTreeSet::new();
        for change in changes {
            let bad=||infinity_service::call::notify_error(infinity_core::messages::skyhooks::INVALID_REAGENTS);
            let definition=planet.reagents.iter().find(|definition|definition.type_id==i64::from(change.type_id)).ok_or_else(bad)?;
            if !seen.insert(change.type_id) || change.secured<0 || change.unsecured<0 || change.secured>definition.secured_capacity || change.unsecured>definition.unsecured_capacity || change.last_cycle>now {return Err(bad());}
            let mut stock=skyhooks::StockRow {item_id:item,type_id:i64::from(change.type_id),secure:change.secured,surplus:change.unsecured,phase:0,split_phase:0,credit_num:0,credit_den:1,secure_credit_num:0,secure_credit_den:1};
            production::advance(&mut stock,definition,now-change.last_cycle)?;
            skyhooks::save_stock(tx,&stock).await.map_err(db_err)?;
        }
        if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
        row.revision+=1;
        super::notices::changed(tx,outbox,&row,changed).await?;
        Ok(Projection {stocks:skyhooks::stocks(tx,item).await.map_err(db_err)?,row,definitions:current})
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}
