//! Authenticated online theft links and the atomic surplus-to-pickup terminal.
//! Mirrors `linkWithShip.InitiateLink`/`InitiateLinkQuick`; the latter changes
//! duration only after trusted account GM authorization. Successful theft creates
//! a real abandoned pickup container and empties surplus, never secure stock.
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
use infinity_core::{consts::FILETIME_SECOND,time::filetime_now};
use infinity_storage::dao::{skyhooks::{self,SkyhookRow},characters::{ship,persistence}};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use infinity_sde::space_components::skyhooks::TYPE_REAGENT_SILO;
use crate::{db::outbox::{Outbox,dispatch_world},space::skyhooks::links::Link};
use super::{authority,model::Resources,production,notices};

/// Equinox expansion notes, Orbital Skyhooks: linking requires shield below 10%.
const LINK_SHIELD_THRESHOLD:f64=0.1;
pub(crate) fn clear(row:&mut SkyhookRow) {row.link_character=None;row.link_ship=None;row.link_started=None;row.link_complete=None;row.link_alerts=0;}

/// Graphic silo locators may lie inside the parent's physical sphere. Eject
/// along the admitted linker's ray, outside both surfaces, not into either
/// collider. The can and a ship-sized pickup approach must have clear space.
fn pickup_position(s:&crate::space::System,link:&Link,root_radius:f64)->Option<[f64;3]> {
    use crate::space::{add,sub,scale,dot,len,dist};
    let (parent,silo,ship)=(s.sampled_ball(link.parent)?,s.sampled_ball(link.silo)?,s.sampled_ball(link.ship)?);
    let ray=sub(ship.pos,silo.pos);let length=len(ray);
    if !length.is_finite()||length<=0.0||!root_radius.is_finite()||root_radius<=0.0 {return None;}
    let direction=scale(ray,1.0/length);
    let exit=|center,radius:f64| {
        let offset=sub(silo.pos,center);let projection=dot(offset,direction);
        let discriminant=projection*projection-dot(offset,offset)+radius*radius;
        discriminant.is_finite().then(||if discriminant>=0.0 {(-projection+discriminant.sqrt()).max(0.0)}else{0.0})
    };
    // World coordinates can be astronomical; clear floating-point rounding
    // at the surfaces without introducing a gameplay placement distance.
    let rounding=parent.pos.into_iter().chain(silo.pos).map(f64::abs).fold(1.0,f64::max)*f64::EPSILON*16.0;
    let mut distance=(f64::from(silo.radius)+root_radius).max(exit(parent.pos,f64::from(parent.radius)+root_radius)?)+rounding;
    // A prior pickup can legitimately remain on this ray after being emptied.
    // Pass an overlapping physical obstacle once, then validate the final
    // coordinates against every collider; unresolved geometry is refused.
    for other in s.balls().filter(|ball|ball.massive) {
        let center=s.sample_position(other.id)?;
        if dist(add(silo.pos,scale(direction,distance)),center)<root_radius+f64::from(other.radius) {
            distance=distance.max(exit(center,f64::from(other.radius)+root_radius)?+rounding);
        }
    }
    let position=add(silo.pos,scale(direction,distance));
    let approach=add(position,scale(direction,root_radius+f64::from(ship.radius)+infinity_core::consts::MAX_CARGO_CONTAINER_TRANSFER_DISTANCE/2.0));
    if !position.into_iter().chain(approach).all(f64::is_finite) {return None;}
    for other in s.balls().filter(|ball|ball.massive||ball.id==link.silo) {
        let center=s.sample_position(other.id)?;
        if dist(position,center)<root_radius+f64::from(other.radius)
            ||(other.id!=link.ship&&dist(approach,center)<f64::from(ship.radius)+f64::from(other.radius)) {return None;}
    }
    Some(position)
}

pub(crate) async fn initiate(resources:Resources,identity:Identity,silo:i64,quick:bool)->Result<(),CallError> {
    let character=identity.char_id;
    if quick {authority::gm(&resources.db,character).await?;}
    let current=ship::current(&resources.db,character).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let system=current.system.ok_or_else(authority::refused)?;
    let ship_id=current.ship.ok_or_else(authority::refused)?;
    if current.station.is_some()||identity.ship_id!=Some(ship_id)||identity.system_id!=Some(system) {return Err(authority::refused());}
    let component=resources.sde.space_components.silo(TYPE_REAGENT_SILO).ok_or_else(authority::refused)?.clone();
    let observed=resources.world.with(system,move |s| {
        let parent=s.skyhook_parent(silo)?;
        let row=s.skyhook_row(parent)?.clone();
        let (max,health)=s.combat_health_scalars(silo)?;
        if max[0]<=0.0||health[0]/max[0]>=LINK_SHIELD_THRESHOLD {return None;}
        let (membership,origin)=s.skyhook_link_admission(parent,silo,character,ship_id,component.range_m)?;
        let ty=s.ball(ship_id)?.type_id;
        Some((row,membership,origin,ty))
    }).await.flatten().ok_or_else(authority::refused)?;
    let ty=resources.sde.types.get(observed.3).ok_or_else(authority::refused)?;
    if !resources.sde.typelists.contains(component.ship_type_list,ty.type_id,ty.group_id,ty.category_id) {return Err(authority::refused());}
    let now=filetime_now();
    if component.omega_only {
        let user=persistence::user_for_character(&resources.db,character).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        if infinity_service::subscriptions::current(&resources.db,user,now).await?!=infinity_service::subscriptions::OMEGA {return Err(authority::refused());}
    }
    // These optional costs have no resource authority in this component build.
    // A future non-null component requires that authority, never a free fallback.
    if component.character_energy_cost.is_some()||component.interference_cost.is_some() {return Err(authority::refused());}
    let pin=crate::lua::retained_content(crate::lua::content::skyhooks::NAMESPACE,&observed.0.content_version)?;
    let policy=pin.skyhooks().ok_or_else(authority::refused)?.clone();
    let (definitions,_admission)=production::admitted_current()?;
    let friendly=authority::authorised(&resources.db,character,&observed.0).await?;
    let duration=if quick {policy.quick_link_seconds}else if friendly {policy.friendly_link_seconds}else{policy.hostile_link_seconds};
    let link=Link{parent:observed.0.item_id,silo,character,ship:ship_id,corporation:observed.0.corporation_id,membership:observed.1,
        started:now,complete:now+duration*FILETIME_SECOND,window_generation:observed.0.window_generation,range:component.range_m,
        live:Arc::new(AtomicBool::new(true)),pending:false,dbuffs:component.dbuffs};
    let world=resources.world.clone();
    let row=resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (link,definitions,expected,policy)=(link.clone(),definitions.clone(),observed.0.clone(),policy.clone());
        Box::pin(async move {
            let before=skyhooks::lock(tx,link.parent).await.map_err(db_err)?.ok_or_else(authority::refused)?;
            if before.corporation_id!=expected.corporation_id||before.window_generation!=link.window_generation||before.link_ship.is_some()||!before.active||!before.window_open
                ||before.window_end.is_none_or(|end|now>=end)||before.silo_id!=Some(silo) {return Err(authority::refused());}
            if authority::authorised(tx,character,&before).await?!=friendly {return Err(authority::refused());}
            let mut row=before.clone();
            let changed=production::settle_in(tx,&mut row,now,&definitions).await?;
            if !skyhooks::stocks(tx,row.item_id).await.map_err(db_err)?.iter().any(|s|s.surplus>0) {return Err(authority::refused());}
            row.link_character=Some(character);row.link_ship=Some(ship_id);row.link_started=Some(now);row.link_complete=Some(link.complete);
            if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
            row.revision+=1;
            super::deadlines::schedule_alerts(tx,&row,&policy,friendly).await?;
            notices::changed(tx,outbox,&row,changed).await?;
            Ok(row)
        })
    },|row,outbox|async move {dispatch_world(row,outbox,&world)}).await?;
    // Admission is rechecked against the real ship after the row commits.
    let installed=resources.world.with(system,{let link=link.clone();let row=row.clone();move |s|{s.update_skyhook(row);s.install_skyhook_link(link)}}).await.unwrap_or(false);
    if !installed {cancel(&resources,row.item_id,now).await?;return Err(authority::refused());}
    if component.apply_pvp {crate::services::crimewatch::pvp_activate(&resources.world,character);}
    let jumps=if friendly {policy.friendly_alert_jumps}else{0};
    if let Err(error)=notices::alert(&resources,row.item_id,now,0,jumps).await {tracing::warn!(?error,item=row.item_id,"initial skyhook alert awaits scheduler");}
    crate::scheduler::wake();
    Ok(())
}
pub(crate) async fn cancel(resources:&Resources,item:i64,started:i64)->Result<(),CallError> {
    let world=resources.world.clone();
    let row=resources.db.transaction(|tx,outbox:&mut Outbox|Box::pin(async move {
        let Some(before)=skyhooks::lock(tx,item).await.map_err(db_err)? else {return Ok(None);};
        if before.link_started!=Some(started) {return Ok(None);}
        let mut row=before.clone();clear(&mut row);
        if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
        row.revision+=1;notices::changed(tx,outbox,&row,false).await?;Ok(Some(row))
    }),|row,outbox|async move {dispatch_world(row,outbox,&world)}).await?;
    if let Some(row)=row {super::recovery::publish(resources,&row).await?;}
    Ok(())
}
pub(crate) async fn complete(resources:&Resources,link:Link)->Result<(),CallError> {
    let now=filetime_now();
    if !link.live.load(Ordering::Acquire)||now<link.complete {return Err(authority::refused());}
    let (definitions,_admission)=production::mechanical_current()?;
    let (parent,started,ship)=(link.parent,link.started,link.ship);
    let system=resources.world.online_session(link.character).and_then(|session|session.system_id).ok_or_else(authority::refused)?;
    let root_radius=resources.sde.types.get(infinity_core::consts::TYPE_CARGO_CONTAINER).and_then(|ty|ty.radius)
        .filter(|radius|radius.is_finite()&&*radius>0.0).ok_or_else(authority::refused)? as f32 as f64;
    let position=resources.world.with(system,move |s| {
        let proof=s.skyhook_link_proof(parent,started)?;
        if proof.ship!=ship {return None;}
        pickup_position(s,&proof,root_radius)
    }).await.flatten().ok_or_else(authority::refused)?;
    let world=resources.world.clone();
    let result=resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (definitions,link,sde)=(definitions.clone(),link.clone(),resources.sde.clone());
        Box::pin(async move {
            let before=skyhooks::lock(tx,link.parent).await.map_err(db_err)?.ok_or_else(authority::refused)?;
            if !link.live.load(Ordering::Acquire)||before.link_ship!=Some(link.ship)||before.link_started!=Some(link.started)||before.window_generation!=link.window_generation
                ||!before.window_open||!before.active||before.window_end.is_none_or(|end|now>=end) {return Err(authority::refused());}
            let mut row=before.clone();
            let changed=production::settle_in(tx,&mut row,now,&definitions).await?;
            let mut stocks=skyhooks::stocks(tx,row.item_id).await.map_err(db_err)?;
            let amounts:Vec<_>=stocks.iter().filter(|s|s.surplus>0).map(|s|(s.type_id,s.surplus)).collect();
            if amounts.is_empty() {return Err(authority::refused());}
            let root=crate::services::inventory::persistent_debris::create_drop(tx,&sde,crate::services::inventory::persistent_debris::DropSource{item:row.item_id,corporation:row.corporation_id,system:row.system_id,type_id:infinity_sde::space_components::skyhooks::TYPE_SKYHOOK},position,now,&amounts,false,None).await?;
            for stock in &mut stocks {stock.surplus=0;skyhooks::save_stock(tx,stock).await.map_err(db_err)?;}
            clear(&mut row);row.window_open=false;row.window_end=Some(now);
            if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
            row.revision+=1;notices::window(outbox,&row,"Ended")?;notices::changed(tx,outbox,&row,changed).await?;
            Ok((row,root))
        })
    },|value,outbox|async move {dispatch_world(value,outbox,&world)}).await?;
    super::recovery::publish(resources,&result.0).await?;
    resources.world.publish_persistent_debris(result.1).await.map_err(db_err)?;
    super::deadlines::advance(resources,result.0.item_id,now).await?;
    crate::scheduler::wake();
    Ok(())
}
