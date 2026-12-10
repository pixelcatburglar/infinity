//! Filament validation, immutable encounter allocation and atomic deployment.
//! Client game modes supply hull lists and key counts; the retained authored
//! package supplies timers and plans. IDs use the existing item sequence, and
//! all leases, objects, keys and solo entry commit in the shared transfer.
use std::{collections::{BTreeMap,BTreeSet},sync::{Arc,atomic::{AtomicBool,Ordering}}};
use infinity_service::{call::{CallError,db_err},identity::Identity};
use infinity_storage::{Executor,dao::{abyssal::{runs,members,rooms,objects,leases,types::{Run,Member,Room,Object,ObjectKind,Origin,RunState,MemberState}},items::{loading::{self,Item,ItemQuery},npc_loot,quantities::{self,QuantityChange}}}};
use infinity_core::{consts::FLAG_CARGO,time::{filetime_now,filetime_ticks_from_seconds}};
use crate::{db::{Db,outbox::Outbox},space::World,lua::content::abyssal::model::{CompiledAbyssContent,RunPlan}};

static ADMISSION:AtomicBool=AtomicBool::new(true);
static ADMISSION_GATE:tokio::sync::RwLock<()>=tokio::sync::RwLock::const_new(());
pub(crate) async fn close_admission()->tokio::sync::RwLockWriteGuard<'static,()> {
    ADMISSION.store(false,Ordering::Release);
    ADMISSION_GATE.write().await
}

#[derive(Clone)]
pub(crate) struct PreparedDeployment {
    pub run:Run,pub members:Vec<Member>,pub rooms:Vec<Room>,pub objects:Vec<Object>,pub plan:RunPlan,
    pub entrance_id:i64,
    pub filament_id:i64,pub filament_quantity:i64,
    pub filament:Item,
    pub content:Arc<CompiledAbyssContent>,
}

pub(crate) async fn prepare(db:&Db,world:&Arc<World>,identity:&Identity,item:i64,mode:i64,mut eligible:Vec<i64>,content:Arc<CompiledAbyssContent>,content_digest:String)->Result<PreparedDeployment,CallError> {
    if !ADMISSION.load(Ordering::Acquire){return Err(super::refusal(super::CAPACITY))}
    let (Some(system),Some(ship))=(identity.system_id,identity.ship_id) else{return Err(super::refusal(super::DOCKED))};
    if let Some(online)=world.online_session(identity.char_id) {
        if !world.ship_change_ready(identity.char_id,online.session_id,filetime_now()){return Err(super::refusal(super::SESSION_CHANGING))}
    }
    if super::access::reserved(world.sde(),system){return Err(super::refusal(super::INVALID))}
    let policy=content.definitions.modes.iter().find(|row|row.id==mode).ok_or_else(||super::refusal(super::INVALID))?;
    if members::reserved_for_character(db,identity.char_id).await.map_err(db_err)?.is_some(){return Err(super::refusal(super::ALREADY_ACTIVE))}
    let key=loading::load_items(db,ItemQuery::Id(item)).await.map_err(db_err)?.pop().ok_or_else(||super::refusal(super::KEY_MISSING))?;
    let ty=world.sde().types.get(key.type_id).ok_or_else(||super::refusal(super::KEY_TYPE))?;
    if ty.group_id!=Some(content.definitions.admission.filament_group){return Err(super::refusal(super::KEY_TYPE))}
    if key.owner_id!=identity.char_id {return Err(super::refusal(super::KEY_OWNER))}
    if key.location_id!=ship||key.flag_id!=FLAG_CARGO {return Err(super::refusal(super::KEY_REACH))}
    if key.quantity<policy.keys {return Err(super::refusal(super::KEY_AMOUNT))}
    let tier=ty.attribute(content.definitions.loot.filament_tier_attribute).ok_or_else(||super::refusal(super::KEY_TYPE))? as i64;
    let weather=ty.attribute(content.definitions.loot.filament_weather_attribute).ok_or_else(||super::refusal(super::KEY_TYPE))? as i64;
    if content.filament(tier,weather)!=Some(key.type_id){return Err(super::refusal(super::KEY_TYPE))}
    let suspicion=super::access::suspect(&content,world.sde(),system,tier)?;
    let cw=crate::services::crimewatch::control::snapshot(db,identity.char_id).await?;
    if cw.pvp.is_some(){return Err(super::refusal(super::PVP))}
    if suspicion&&cw.safety==crate::services::crimewatch::control::SafetyLevel::Full {return Err(super::refusal(super::SAFETY))}
    eligible.push(identity.char_id);eligible.sort_unstable();eligible.dedup();
    if eligible.len() as i64>policy.max_pilots {return Err(super::refusal(super::CAPACITY))}
    if policy.max_pilots>1 {
        if crate::services::fleets::loot_fleet(identity.char_id).is_none(){return Err(super::refusal(super::NOT_IN_FLEET))}
        if eligible.iter().any(|other|!crate::services::fleets::same_fleet(identity.char_id,*other)){return Err(super::refusal(super::NOT_SAME_FLEET))}
    }
    let character=identity.char_id;let ids=eligible.clone();let allowed=content.hulls.get(&mode).cloned().ok_or_else(||super::refusal(super::SHIP_TYPE))?;
    let list=content.definitions.admission.deployment_exclusion_list;let range=content.definitions.admission.deployment_exclusion_range;
    let sde=world.sde().clone();
    let (origin,member_ships)=world.with(system,move|s| {
        super::access::check_ship(s,character,ship)?;
        let ball=s.sampled_ball(ship).ok_or_else(||super::refusal(super::SHIP_MISSING))?;
        if s.dungeon_restricts_deployment(ball.pos){return Err(super::refusal(super::IN_DUNGEON))}
        if s.balls().any(|target|target.id!=ship&&sde.types.get(target.type_id).is_some_and(|ty|sde.typelists.contains(list,ty.type_id,ty.group_id,ty.category_id))
            &&s.sample_position(target.id).is_some_and(|position|crate::space::dist(ball.pos,position)<=range)) {return Err(super::refusal(super::PROXIMITY))}
        let mut ships=Vec::with_capacity(ids.len());
        for char_id in ids {
            let ball=s.pilot_ball(char_id).ok_or_else(||super::refusal(super::NOT_SAME_FLEET))?;
            if !allowed.contains(&ball.type_id){return Err(super::refusal(super::SHIP_TYPE))}
            ships.push((char_id,ball.id));
        }
        Ok((Origin{system_id:system,x:ball.pos[0],y:ball.pos[1],z:ball.pos[2]},ships))
    }).await.ok_or_else(||super::refusal(super::INVALID))??;
    let plan=content.generate_run(mode,tier,weather,crate::handshake::random_u64()).map_err(CallError::Internal)?;
    let mut occupied=BTreeSet::new();
    for run in runs::active(db).await.map_err(db_err)? {for lease in leases::list(db,run.run_id).await.map_err(db_err)? {occupied.insert(lease.system_id);}}
    let mut pool:Vec<_>=world.sde().map.systems().filter(|row|super::access::reserved(world.sde(),row.solar_system_id)&&!occupied.contains(&row.solar_system_id)).map(|row|row.solar_system_id).collect();
    pool.sort_unstable();
    if pool.len()<3 {return Err(super::refusal(super::CAPACITY))}
    let count=2+plan.rooms.iter().map(|room|room.npcs.len()+room.objects.len()).sum::<usize>();
    let allocated=npc_loot::reserve_ids(db,count as i64).await.map_err(db_err)?;
    let run_id=allocated[0];let entrance_id=allocated[1];let at=filetime_now();let generation=1;
    let run=Run {run_id,generation,revision:0,owner_id:identity.char_id,mode_id:mode,tier,weather,content_version:content.definitions.version.clone(),content_digest,
        sampled_plan:serde_json::to_value(&plan).map_err(|e|CallError::Internal(e.into()))?,origin,created_at:at,
        entrance_expires_at:at+filetime_ticks_from_seconds(content.definitions.admission.trace_lifetime_seconds),duration:filetime_ticks_from_seconds(content.definitions.admission.run_duration_seconds),
        started_at:None,deadline:None,entrance_open:true,state:RunState::Open,finished_at:None};
    let members=member_ships.into_iter().map(|(character_id,ship_id)|Member{run_id,character_id,ship_id,generation,revision:0,room:None,state:MemberState::Eligible,entered_at:None,finished_at:None}).collect();
    let rooms=plan.rooms.iter().zip(pool).map(|(plan,system_id)|Room{run_id,room:plan.ordinal,system_id,generation,revision:0,activated:false}).collect();
    let mut objects=vec![Object{object_id:entrance_id,run_id,room:0,generation,revision:0,kind:ObjectKind::Entrance,accepted_death_at:None,loot_claimed_at:None}];
    let mut cursor=2;
    for room in &plan.rooms {
        let npcs=&allocated[cursor..cursor+room.npcs.len()];cursor+=room.npcs.len();
        let scenery=&allocated[cursor..cursor+room.objects.len()];cursor+=room.objects.len();
        for (id,npc) in npcs.iter().zip(&room.npcs) {objects.push(Object{object_id:*id,run_id,room:room.ordinal,generation,revision:0,kind:if npc.required{ObjectKind::RequiredNpc}else{ObjectKind::OptionalNpc},accepted_death_at:None,loot_claimed_at:None});}
        for (id,object) in scenery.iter().zip(&room.objects) {objects.push(Object{object_id:*id,run_id,room:room.ordinal,generation,revision:0,kind:super::encounter::object_kind(object.kind,room.ordinal),accepted_death_at:None,loot_claimed_at:None});}
    }
    let filament=Item{item_id:key.item_id,type_id:key.type_id,owner_id:key.owner_id,location_id:key.location_id,flag_id:key.flag_id,quantity:key.quantity,singleton:key.singleton,
        group_id:i64::from(ty.group_id.unwrap_or(0)),category_id:i64::from(ty.category_id.unwrap_or(0)),custom_info:key.custom_info,binding_owner:key.binding_owner};
    Ok(PreparedDeployment{run,members,rooms,objects,plan,entrance_id,filament_id:item,filament_quantity:policy.keys,filament,content})
}

pub(crate) async fn insert_in(ex:&(impl Executor+?Sized),prepared:&PreparedDeployment)->Result<(),CallError> {
    let mut changes=BTreeMap::new();let left=prepared.filament.quantity-prepared.filament_quantity;
    changes.insert(prepared.filament_id,QuantityChange::new(&prepared.filament,(left>0).then_some(left)));
    if !quantities::apply(ex,&changes).await.map_err(db_err)? {return Err(super::refusal(super::KEY_AMOUNT))}
    runs::insert(ex,&prepared.run).await.map_err(db_err)?;
    for room in &prepared.rooms {rooms::insert(ex,room).await.map_err(db_err)?;}
    let systems=[prepared.rooms[0].system_id,prepared.rooms[1].system_id,prepared.rooms[2].system_id];
    if !leases::claim(ex,prepared.run.run_id,prepared.run.generation,&systems).await.map_err(db_err)? {return Err(super::refusal(super::CAPACITY))}
    for member in &prepared.members {members::insert(ex,member).await.map_err(db_err)?;}
    for object in &prepared.objects {objects::insert(ex,object).await.map_err(db_err)?;}
    Ok(())
}

pub(crate) async fn deploy(db:&Db,world:&Arc<World>,identity:&Identity,prepared:PreparedDeployment)->Result<(),CallError> {
    let _admission=ADMISSION_GATE.read().await;
    if !ADMISSION.load(Ordering::Acquire){return Err(super::refusal(super::CAPACITY))}
    if prepared.run.owner_id!=identity.char_id{return Err(super::refusal(super::KEY_OWNER))}
    let mode=prepared.content.definitions.modes.iter().find(|mode|mode.id==prepared.run.mode_id).ok_or_else(||super::refusal(super::INVALID))?;
    if mode.max_pilots==1 {
        let key=prepared.members.iter().find(|member|member.character_id==identity.char_id).ok_or_else(||super::refusal(super::INVALID))?.key();
        let source=prepared.run.origin.system_id;let destination=prepared.rooms[0].system_id;let position=prepared.plan.rooms[0].arrival;
        super::notifications::entrance(world,&prepared).await?;
        let entrance=prepared.entrance_id;
        if let Err(error)=super::transfer::execute(db,world,identity,source,destination,position,super::transfer::Intent{key,operation:super::transfer::Operation::SoloDeploy(Arc::new(prepared))}).await {
            world.with(source,move|s|{s.remove_ball(entrance);}).await;
            return Err(error);
        }
    }else{
        let prepared=Arc::new(prepared);
        db.transaction(|tx,_:&mut Outbox| {let prepared=prepared.clone();Box::pin(async move {insert_in(tx,&prepared).await})},|(),outbox|async move{crate::db::outbox::dispatch_world((),outbox,world)}).await?;
        super::notifications::entrance(world,&prepared).await?;
    }
    Ok(())
}
