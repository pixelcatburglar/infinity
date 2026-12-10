//! Personal deployment from real batched ship.Drop inventory sources.
//! Mirrors eveMisc.LaunchFromShip and the mercenaryden registration events.
//! Canonical hold settlement, parent locks and workforce prelocks protect the
//! source and one-den-per-skyhook admission; refusals never consume inventory.
use infinity_core::{consts::{GROUP_CONTROL_TOWER,KNOWN_SPACE_SYSTEM_START,WORMHOLE_SYSTEM_START,mercenary_dens::{TYPE_TEMPERATE_PLANET,GROUP_MERCENARY_DEN}},time::filetime_now};
use infinity_service::{call::{CallError,db_err},identity::Identity,items::load_items};
use infinity_storage::dao::{mercenary_dens::{self,Row},skyhooks,characters::ship,items::{loading::ItemQuery,parent_locks::{LockRequest,LockStrength}}};
use crate::{db::outbox::{Outbox,dispatch_world},services::combat::loaded::LoadedHolds,space};
use super::{model::Resources,authority::refused,production};

pub(crate) async fn deploy(resources:Resources,identity:Identity,source:i64,quantity:i64,behalf:Option<i64>)->Result<i64,CallError> {
    let result=deploy_owned(&resources,&identity,source,quantity,behalf).await;
    if result.is_err() {
        let mut outbox=Outbox::default();
        let type_id=load_items(&resources.db,&resources.sde,ItemQuery::Id(source)).await.map_err(db_err)?.into_iter().next().map(|item|item.type_id);
        if let Some(type_id)=type_id {super::notices::invalid(&mut outbox,identity.char_id,type_id,infinity_core::messages::mercenary_dens::REGISTRATION_INVALID);}
        dispatch_world((),outbox,&resources.world)?;
    }
    result
}
async fn deploy_owned(resources:&Resources,identity:&Identity,source:i64,quantity:i64,behalf:Option<i64>)->Result<i64,CallError> {
    if quantity!=1||behalf.is_some_and(|owner|owner!=identity.char_id)||identity.station_id.is_some() {return Err(refused());}
    let policy=production::current()?;
    let ship_id=identity.ship_id.ok_or_else(refused)?;let system=identity.system_id.ok_or_else(refused)?;
    let map=resources.sde.map.system(system).ok_or_else(refused)?;
    if !(KNOWN_SPACE_SYSTEM_START..WORMHOLE_SYSTEM_START).contains(&system)||map.faction_id.is_some()||map.security.is_none_or(|v|!v.is_finite()||v>policy.max_security) {return Err(refused());}
    let rows=skyhooks::list(&resources.db,Some(system),None).await.map_err(db_err)?;
    let character=identity.char_id;
    let position=resources.world.with(system,move |actor| {
        let ball=actor.sampled_ball(ship_id)?;
        if actor.pilot_ball(character).is_none_or(|pilot|pilot.id!=ship_id)||ball.cloak!=0||ball.mode==space::MODE_WARP {return None;}
        Some(ball.pos)
    }).await.flatten().ok_or_else(refused)?;
    let hook=rows.into_iter().filter(|row|row.active&&row.state!="destroyed")
        .filter(|row|resources.sde.map.celestials(system).any(|planet|planet.item_id==row.planet_id&&planet.type_id==Some(i64::from(TYPE_TEMPERATE_PLANET))))
        .min_by(|a,b|space::dist(position,[a.x,a.y,a.z]).total_cmp(&space::dist(position,[b.x,b.y,b.z]))).ok_or_else(refused)?;
    let source_type=load_items(&resources.db,&resources.sde,ItemQuery::Id(source)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?.type_id;
    if !policy.den_types.contains(&source_type) {return Err(refused());}
    let radius=resources.sde.types.get(source_type).and_then(|ty|ty.radius).filter(|radius|radius.is_finite()&&*radius>0.0).ok_or_else(refused)?;
    let _access=resources.world.reserve_structure_access(system,space::access::Target::Skyhook(hook.item_id),character,ship_id,policy.skyhook_range_m+policy.deployment_range_m+radius).await?;
    let (own_range,tower_range,deploy_range,hook_range)=(policy.own_group_range_m,policy.control_tower_range_m,policy.deployment_range_m,policy.skyhook_range_m);
    let hook_id=hook.item_id;
    let placed=resources.world.with(system,move |actor| {
        let position=actor.component_drop_position(ship_id,radius,deploy_range,&[(GROUP_MERCENARY_DEN,own_range),(GROUP_CONTROL_TOWER,tower_range)],&[])?;
        let parent=actor.sampled_ball(hook_id)?;
        let gap=space::dist(position,parent.pos)-radius-f64::from(parent.radius);
        (gap.is_finite()&&gap.max(0.0)<=hook_range).then_some(position)
    }).await.flatten().ok_or_else(refused)?;
    let prepared=production::Prepared::prepare(&resources.db,&[system]).await?;
    let armed=LoadedHolds::arm(&resources.world,&[(system,ship_id)],refused()).await?;
    let _ship_guard=resources.world.lock_ship(ship_id).await;
    let mut held=LoadedHolds::lock(&resources.world,armed,refused()).await?;let settlement=held.settlement();
    let now=filetime_now();let mut seed=[0u8;8];getrandom::fill(&mut seed).map_err(|error|db_err(anyhow::anyhow!("mercenary den seed: {error}")))?;
    let seed=i64::from_le_bytes(seed);let world=resources.world.clone();
    held.may_execute();
    let result=resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (prepared,settlement,policy,sde,identity,hook)=(prepared.clone(),settlement.clone(),policy.clone(),resources.sde.clone(),identity.clone(),hook.clone());
        Box::pin(async move {
            if !prepared.admit(tx,&[],&[identity.corp_id],&[character]).await? {return Err(refused());}
            let network=prepared.prelock(tx).await?;
            let current=ship::current(tx,character).await.map_err(db_err)?.ok_or_else(refused)?;
            if current.station.is_some()||current.system!=Some(system)||current.ship!=Some(ship_id) {return Err(refused());}
            let (maximum,_)=super::authority::maximum(tx,&sde,character,now).await?;
            if i64::try_from(mercenary_dens::list(tx,None,Some(character)).await.map_err(db_err)?.len()).map_err(db_err)? >= maximum {return Err(refused());}
            let parent=skyhooks::lock(tx,hook.item_id).await.map_err(db_err)?.ok_or_else(refused)?;
            if !parent.active||parent.state=="destroyed"||parent.system_id!=system||mercenary_dens::by_skyhook(tx,parent.item_id).await.map_err(db_err)?.is_some() {return Err(refused());}
            let locks=infinity_service::items::custody::lock_items(tx,&sde,&[LockRequest{item_id:ship_id,strength:LockStrength::Update},LockRequest{item_id:source,strength:LockStrength::Update}],&[]).await?;
            settlement.settle_in(tx,outbox).await?;settlement.refresh_cargo_on_commit(outbox);
            let item=load_items(tx,&sde,ItemQuery::Id(source)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            if !policy.den_types.contains(&item.type_id)||item.owner_id!=character||item.location_id!=ship_id||!policy.launch_flags.contains(&item.flag_id)||item.quantity<1 {return Err(refused());}
            let item_id=if item.quantity>1 {crate::services::inventory::stacks::split_stack(tx,&sde,Some(&locks),&item,1,character,ship_id,item.flag_id,true).await?}else{source};
            let item=load_items(tx,&sde,ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            if !infinity_storage::dao::items::sovereignty::place(tx,&item,system,character,placed).await.map_err(db_err)? {return Err(refused());}
            let row=Row{item_id,owner_id:character,skyhook_id:parent.item_id,planet_id:parent.planet_id,system_id:system,type_id:item.type_id,
                enabled:false,orphaned:false,reinforced:false,patrol_triggered:false,activation_at:now+policy.activation_seconds*infinity_core::consts::FILETIME_SECOND,reinforced_until:None,
                development:0,anarchy:0,anarchy_workforce_percent:policy.stages[0].workforce_percent,development_at:now,anarchy_at:now,development_remainder:0,anarchy_remainder:0,evolution_paused_at:Some(now),
                production_at:now,production_remainder:0,production_paused_at:Some(now),production_seed:seed,production_ordinal:0,infomorphs:0,content_version:policy.version.clone(),revision:0};
            if !mercenary_dens::insert(tx,&row).await.map_err(db_err)? {return Err(refused());}
            super::deadlines::schedule(tx,&row).await?;
            let item=load_items(tx,&sde,ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            infinity_service::items::notify_owner_item_change(outbox,&item,character,[(infinity_core::consts::IX_LOCATION_ID,marshal::Value::Int(ship_id))]);
            super::notices::registration(outbox,character,item_id,row.type_id);
            prepared.reconcile(network,tx,outbox,&sde).await?;
            Ok(row)
        })
    },|row,outbox|async move {dispatch_world(row,outbox,&world)}).await;
    let row=held.finish(&resources.db,&resources.world,result,&[]).await?;
    if let Err(error)=super::recovery::publish(resources,&row).await {tracing::warn!(?error,item=row.item_id,"committed mercenary den deployment publication failed");}
    crate::scheduler::wake();Ok(row.item_id)
}
