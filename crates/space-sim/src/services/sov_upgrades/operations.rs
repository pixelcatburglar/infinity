//! One-transaction player installation, configuration, uninstall and fuel deposit.
//! Mirrors upgrade/fuel external messengers. Shared cargo gates flush real source
//! quantities; canonical workforce closure admission precedes item row locks.
//! Installation preserves source instance identity and refuses a personal
//! binding when the installed upgrade would belong to the corporation.
use std::collections::{BTreeMap,BTreeSet};
use infinity_core::consts::{DRONE_SCOOP_RANGE,FLAG_CARGO,FLAG_COLONY_RESOURCES_HOLD};
use infinity_storage::dao::{sov_upgrades as dao,items::{self,loading::ItemQuery,parent_locks::{LockRequest,LockStrength},quantities::{self,QuantityChange}},characters::ship};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use crate::{db::outbox::{Outbox,dispatch_world},services::{combat::loaded::LoadedHolds,workforce::network::Prepared}};
use super::{model::*,authority,simulation::State,allocation::AllocationCause};
#[derive(Clone)]
enum Mutation {Configure{new:Vec<i64>,configuration:Vec<UpgradeConfiguration>},Uninstall(i32),Fuel{item:i64,amount:i64}}
impl Mutation {fn sources(&self)->&[i64]{match self {Self::Configure{new,..}=>new,Self::Fuel{item,..}=>std::slice::from_ref(item),Self::Uninstall(_)=>&[]}}}
pub(crate) async fn process_configuration(resources:Resources,identity:Identity,hub:i64,mut new_upgrades:Vec<i64>,configuration:Vec<UpgradeConfiguration>)->Result<HubUpgrades,CallError>{
    new_upgrades.sort_unstable();
    apply(resources,identity,hub,Mutation::Configure{new:new_upgrades,configuration}).await
}
pub(crate) async fn uninstall(resources:Resources,identity:Identity,hub:i64,type_id:i32)->Result<(),CallError>{apply(resources,identity,hub,Mutation::Uninstall(type_id)).await.map(|_|())}
pub(crate) async fn add(resources:Resources,identity:Identity,hub:i64,item:i64,amount:i64)->Result<(),CallError>{
    if amount<=0{return Err(authority::refused());}apply(resources,identity,hub,Mutation::Fuel{item,amount}).await.map(|_|())
}
async fn apply(resources:Resources,identity:Identity,hub:i64,mutation:Mutation)->Result<HubUpgrades,CallError>{
    let expected=authority::hub(&resources.db,hub).await?;
    let network=Prepared::prepare(&resources.db,&[expected.system.system_id]).await?;
    let resource_definitions=crate::services::skyhooks::production::current()?;
    let pin=crate::lua::content_policy("sov_upgrades")?;
    let definitions=pin.sov_upgrades().cloned().ok_or_else(authority::refused)?;
    let has_source=!mutation.sources().is_empty();
    let ship_id=identity.ship_id;
    if has_source && (identity.station_id.is_some() || identity.system_id!=Some(expected.system.system_id) || ship_id.is_none()) {return Err(authority::refused());}
    let ships:Vec<_>=if has_source{vec![(expected.system.system_id,ship_id.ok_or_else(authority::refused)?)]}else{Vec::new()};
    let armed=LoadedHolds::arm(&resources.world,&ships,authority::refused()).await?;
    let ship_ids:Vec<_>=ships.iter().map(|(_,ship)|*ship).collect();
    let _ships=resources.world.lock_ships(&ship_ids).await;
    let _acl=infinity_social::access_groups::lock().await;
    let mut held=LoadedHolds::lock(&resources.world,armed,authority::refused()).await?;
    let settlement=held.settlement();
    let _access=if has_source {Some(resources.world.reserve_structure_access(expected.system.system_id,crate::space::access::Target::Hub(hub),identity.char_id,ship_id.ok_or_else(authority::refused)?,DRONE_SCOOP_RANGE).await?)}else{None};
    let _admission=crate::lua::admit_content(&pin)?;
    let now=infinity_core::time::filetime_now();let world=resources.world.clone();held.may_execute();
    let result=resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (network,expected,resource_definitions,definitions,mutation,sde,settlement)=(network.clone(),expected.clone(),resource_definitions.clone(),definitions.clone(),mutation.clone(),resources.sde.clone(),settlement.clone());
        Box::pin(async move {
            if !network.admit(tx,&[],&[expected.owner_id],&[identity.char_id]).await? {return Err(authority::refused());}
            let locked=network.prelock(tx).await?;
            let current=authority::hub(tx,hub).await?;
            if current!=expected {return Err(authority::refused());}
            if !matches!(mutation,Mutation::Fuel{..}) {authority::access(tx,identity,&current,true).await?;}
            dao::initialize(tx,hub,current.system.ownership_epoch,now,&definitions.version).await.map_err(db_err)?;
            // Settle the previous committed rates and reconcile the real current
            // network before changing configuration; routing never sees converters.
            locked.reconcile(tx,outbox,&sde,&resource_definitions).await?;
            let mut state=State::load(tx,hub).await?.ok_or_else(authority::refused)?;
            state.settle(now);
            if matches!(mutation,Mutation::Fuel{..}) {authority::fuel_access(tx,identity,&current,state.row.fuel_acl).await?;}
            if has_source {
                let live=ship::current(tx,identity.char_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
                if live.ship!=ship_id || live.station.is_some() || live.system!=Some(current.system.system_id){return Err(authority::refused());}
            }
            settlement.lock_roots_in(tx).await?;settlement.settle_in(tx,outbox).await?;
            let mut requests=settlement.item_requests();
            if let Mutation::Uninstall(type_id)=&mutation {
                let row=state.upgrades.iter().find(|u|u.type_id==*type_id).ok_or_else(authority::not_found)?;
                requests.push(LockRequest{item_id:row.item,strength:LockStrength::Update});
            }
            requests.extend(mutation.sources().iter().copied().chain(ship_id.filter(|_|has_source)).map(|item_id|LockRequest{item_id,strength:LockStrength::Update}));
            let _items=infinity_service::items::custody::lock_items(tx,&sde,&requests,mutation.sources()).await?;
            match &mutation {
                Mutation::Configure{new,configuration}=>{
                    state.definitions=definitions.clone();state.row.definition_version=definitions.version.clone();
                    let mut seen=BTreeSet::new();let mut groups=BTreeSet::new();
                    let mut added=BTreeSet::new();
                    for &item_id in new {
                        if !seen.insert(item_id){return Err(authority::bad_request());}
                        let source=source(tx,&sde,identity,item_id,ship_id,false).await?;
                        let definition=definitions.upgrade(source.type_id).ok_or_else(authority::bad_request)?;
                        if state.upgrades.iter().any(|u|u.type_id==source.type_id) || !added.insert(source.type_id){return Err(authority::conflict());}
                        let binding_owner=source.binding_owner;
                        if binding_owner.is_some_and(|owner|owner!=current.owner_id){return Err(authority::refused());}
                        debit(tx,outbox,&source,1).await?;
                        let installed=items::sov_upgrades::install(tx,hub,current.owner_id,source.type_id,binding_owner).await.map_err(db_err)?;
                        if let Some(owner)=binding_owner{infinity_service::soul_bound::notify_changed(outbox,installed,owner,true);}
                        let row=dao::Upgrade{hub,type_id:source.type_id,item:installed,priority:state.upgrades.len() as i64,configured_online:false,power_state:OFFLINE,startup_paid:false};
                        dao::insert_upgrade(tx,&row).await.map_err(db_err)?;state.upgrades.push(row);
                        for requirement in &definition.fuel {state.fuels.entry(requirement.type_id).or_insert(dao::Fuel{hub,type_id:requirement.type_id,amount:0,debt:0,rate:0});}
                    }
                    if configuration.len()!=state.upgrades.len(){return Err(authority::bad_request());}
                    let mut configured=BTreeSet::new();let mut ordered=Vec::new();
                    for (priority,entry) in configuration.iter().enumerate(){
                        if !configured.insert(entry.type_id){return Err(authority::bad_request());}
                        let definition=state.definitions.upgrade(entry.type_id).ok_or_else(authority::bad_request)?;
                        if let Some(group)=&definition.mutually_exclusive_group {if !groups.insert(group){return Err(authority::conflict());}}
                        let mut row=state.upgrades.iter().find(|u|u.type_id==entry.type_id).cloned().ok_or_else(authority::bad_request)?;
                        row.priority=priority as i64;row.configured_online=entry.online;
                        if !entry.online {row.power_state=OFFLINE;row.startup_paid=false;}
                        ordered.push(row);
                    }
                    state.upgrades=ordered;state.row.frozen=false;state.allocate(AllocationCause::PlayerConfiguration);
                }
                Mutation::Fuel{item,amount}=>{
                    let source=source(tx,&sde,identity,*item,ship_id,true).await?;
                    if !state.definitions.upgrades.iter().any(|u|u.fuel.iter().any(|f|f.type_id==source.type_id)){return Err(authority::refused());}
                    debit(tx,outbox,&source,*amount).await?;
                    let fuel=state.fuels.entry(source.type_id).or_insert(dao::Fuel{hub,type_id:source.type_id,amount:0,debt:0,rate:0});
                    fuel.amount=fuel.amount.checked_add(*amount).ok_or_else(authority::refused)?;
                    state.allocate(AllocationCause::External);
                }
                Mutation::Uninstall(type_id)=>{
                    let row=state.upgrades.iter().find(|u|u.type_id==*type_id).cloned().ok_or_else(authority::not_found)?;
                    if !dao::remove_upgrade(tx,hub,*type_id,row.item).await.map_err(db_err)? {return Err(authority::refused());}
                    let item=infinity_service::items::load_items(tx,&sde,ItemQuery::Id(row.item)).await.map_err(db_err)?.into_iter().next().ok_or_else(authority::refused)?;
                    if !quantities::apply(tx,&BTreeMap::from([(row.item,QuantityChange::new(&item,None))])).await.map_err(db_err)? {return Err(authority::refused());}
                    state.upgrades.retain(|u|u.type_id!=*type_id);state.allocate(AllocationCause::PlayerConfiguration);
                }
            }
            settlement.refresh_cargo_on_commit(outbox);
            state.persist(tx,outbox,&current,!matches!(mutation,Mutation::Fuel{..})).await?;
            Ok(super::queries::view(&state))
        })
    },|value,outbox|async move{let result=dispatch_world(value,outbox,&world);crate::scheduler::wake();result}).await;
    held.finish(&resources.db,&resources.world,result,&[]).await
}
async fn source(ex:&(impl infinity_storage::Executor+?Sized),sde:&infinity_sde::Sde,identity:Identity,item:i64,ship:Option<i64>,fuel:bool)->Result<items::loading::Item,CallError>{
    let source=infinity_service::items::load_items(ex,sde,ItemQuery::Id(item)).await.map_err(db_err)?.into_iter().next().ok_or_else(authority::not_found)?;
    if source.owner_id!=identity.char_id || Some(source.location_id)!=ship || source.quantity<=0 || source.singleton
        || fuel && !matches!(source.flag_id,FLAG_CARGO|FLAG_COLONY_RESOURCES_HOLD) {return Err(authority::refused());}
    Ok(source)
}
async fn debit<X:Send>(ex:&(impl infinity_storage::Executor+?Sized),outbox:&mut Outbox<X>,source:&items::loading::Item,amount:i64)->Result<(),CallError>{
    if amount<=0 || amount>source.quantity{return Err(authority::refused());}
    let remaining=source.quantity-amount;
    if !quantities::apply(ex,&BTreeMap::from([(source.item_id,QuantityChange::new(source,(remaining>0).then_some(remaining)))])).await.map_err(db_err)?{return Err(authority::refused());}
    if remaining==0 {infinity_service::items::notify_owner_item_removed(outbox,source.clone(),source.owner_id);}else{
        let mut after=source.clone();after.quantity=remaining;
        infinity_service::items::notify_owner_item_change(outbox,&after,source.owner_id,[(infinity_core::consts::IX_QUANTITY,marshal::Value::Int(source.quantity))]);
    }
    Ok(())
}
