//! Frozen room realization through the ordinary NPC producer and actor admission.
//! No root or child is rerolled; durable object IDs map in ascending order onto
//! NPC slots followed by scenery slots. Accepted deaths alone clear objectives.
use std::{collections::{BTreeMap,BTreeSet},sync::Arc};
use infinity_service::call::{CallError,db_err};
use infinity_storage::dao::abyssal::{rooms,objects,types::{Run,ObjectKind as DurableKind}};
use crate::{db::Db,space::{World,Ball,MODE_RIGID},lua::content::abyssal::model::{RunPlan,ObjectKind}};

pub(crate) async fn activate(db:&Db,world:&Arc<World>,run:&Run,ordinal:i64)->Result<(),CallError> {
    let rows=rooms::list(db,run.run_id).await.map_err(db_err)?;
    let row=rows.into_iter().find(|row|row.room==ordinal).ok_or_else(||super::refusal(super::INVALID))?;
    let run_id=run.run_id;
    let generation=run.generation;
    world.system(row.system_id).await.map_err(CallError::Internal)?;
    let _gate=world.lock_condition_snapshot(row.system_id).await.map_err(db_err)?;
    let existing=world.with(row.system_id,move|s|s.abyssal.as_ref().map(|room|(room.matches(run_id,generation),room.initialized))).await.flatten();
    if existing==Some((true,true)){return Ok(())}
    if existing.is_some_and(|(matches,_)|!matches)||(existing.is_none()&&row.activated){return Err(super::refusal(super::INVALID))}
    let content=crate::lua::retained_abyssal(&run.content_version,&run.content_digest)?;
    let plan:RunPlan=serde_json::from_value(run.sampled_plan.clone()).map_err(|e|CallError::Internal(e.into()))?;
    let plan=plan.rooms.into_iter().find(|room|room.ordinal==ordinal).ok_or_else(||super::refusal(super::INVALID))?;
    let object_rows:Vec<_>=objects::list(db,run.run_id).await.map_err(db_err)?.into_iter().filter(|o|o.room==ordinal).collect();
    if object_rows.len()!=plan.npcs.len()+plan.objects.len() {return Err(CallError::Internal(anyhow::anyhow!("Abyss frozen object plan mismatch")))}
    let dead:BTreeSet<_>=object_rows.iter().filter(|object|object.accepted_death_at.is_some()).map(|object|object.object_id).collect();
    let npc_ids=object_rows[..plan.npcs.len()].iter().map(|o|o.object_id).collect::<Vec<_>>();
    let scenery_ids=object_rows[plan.npcs.len()..].iter().map(|o|o.object_id).collect::<Vec<_>>();
    let admitted:Vec<_>=infinity_storage::dao::abyssal::members::list(db,run_id).await.map_err(db_err)?.into_iter()
        .filter(|member|member.room==Some(ordinal)&&member.state==infinity_storage::dao::abyssal::types::MemberState::Inside).collect();
    let room=crate::space::abyssal::Room {run_id:run.run_id,generation:run.generation,ordinal,deadline:run.deadline.ok_or_else(||super::refusal(super::INVALID))?,
        content_id:run.run_id.to_string(),tier:run.tier,content:content.clone(),plan:plan.clone(),db:db.clone(),objects:object_rows.into_iter().map(|o|(o.object_id,o)).collect::<BTreeMap<_,_>>(),
        npc_ids:npc_ids.clone(),scenery_ids:scenery_ids.clone(),residents:BTreeMap::new(),activated_controllers:BTreeSet::new(),environment:Default::default(),suppressors:Default::default(),last_destiny_step:None,closing:false,initialized:false};
    let installed=world.with(row.system_id,move|s| {
        if s.abyssal.as_ref().is_some_and(|existing|!existing.matches(run_id,generation)){return false}
        if s.abyssal.is_none(){s.abyssal=Some(room);}
        for member in admitted {
            if s.combat_phase(member.ship_id)!=Some(crate::space::combat::CombatPhase::Live){continue}
            let Some(combat_generation)=s.combat_membership_generation(member.ship_id) else{continue};
            if let Some(room)=&mut s.abyssal {
                let ship=member.ship_id;
                room.residents.entry(member.character_id).or_insert(crate::space::abyssal::Resident{member,combat_generation,transport:None});
                s.abyssal_arrivals.remove(&ship);
            }
        }
        true
    }).await.unwrap_or(false);
    if !installed {return Err(super::refusal(super::INVALID))}
    for (slot,npc) in plan.npcs.iter().enumerate().filter(|(_,npc)|npc.controller_slot.is_none()) {
        let id=npc_ids[slot];
        if dead.contains(&id)||world.with(row.system_id,move|s|s.combat_membership_generation(id).is_some()).await==Some(true){continue}
        spawn(db,world,row.system_id,npc_ids[slot],npc.type_id,npc.position,&content).await?;
    }
    for (slot,object) in plan.objects.iter().enumerate() {
        let id=scenery_ids[slot];
        if dead.contains(&id)||world.with(row.system_id,move|s|s.contains(id)).await==Some(true){continue}
        if matches!(object.kind,ObjectKind::Cache|ObjectKind::Extraction|ObjectKind::Suppressor) {
            spawn(db,world,row.system_id,id,object.type_id,object.position,&content).await?;
        } else {
            let mut ball=static_ball(world.sde(),id,object.type_id,object.position,object.kind==ObjectKind::Gate)?;
            if object.kind==ObjectKind::Gate {
                ball.slim.extend([("gameModeID",marshal::Value::Int(run.mode_id)),
                    ("abyssFilamentTypeID",marshal::Value::Int(i64::from(content.filament(run.tier,run.weather).ok_or_else(||super::refusal(super::KEY_TYPE))?)))]);
            }
            world.add_npc_ship(row.system_id,ball).await.map_err(CallError::Internal)?;
        }
    }
    let db=db.clone();
    db.transaction(|tx,_:&mut()|Box::pin(async move {
        if !rooms::activate(tx,run_id,ordinal,generation).await.map_err(db_err)? {return Err(super::refusal(super::INVALID))} Ok(())
    }),|(),()|async{Ok(())}).await?;
    world.with(row.system_id,move|s| {
        if let Some(room)=s.abyssal.as_mut().filter(|room|room.matches(run_id,generation)){room.initialized=true;}
    }).await;
    Ok(())
}

pub(crate) async fn spawn(db:&Db,world:&Arc<World>,system:i64,id:i64,type_id:i32,position:[f64;3],content:&crate::lua::content::abyssal::model::CompiledAbyssContent)->Result<(),CallError> {
    let data=world.sde().types.get(type_id).ok_or_else(||CallError::Internal(anyhow::anyhow!("Abyss NPC type missing")))?;
    let projection=content.types.get(&type_id).ok_or_else(||CallError::Internal(anyhow::anyhow!("Abyss compiled NPC missing")))?;
    use infinity_core::consts::dogma::{ATTR_SHIELD_CAPACITY,ATTR_ARMOR_HP,ATTR_STRUCTURE_HP};
    let capacities=[ATTR_SHIELD_CAPACITY,ATTR_ARMOR_HP,ATTR_STRUCTURE_HP].map(|attr|data.attribute(attr).unwrap_or(0.0));
    let health=[projection.initial_shield.map(|v|if capacities[0]>0.0{v/capacities[0]}else{0.0}).unwrap_or(1.0),
        projection.initial_armor_damage.map(|v|if capacities[1]>0.0{1.0-v/capacities[1]}else{0.0}).unwrap_or(1.0),
        projection.initial_hull_damage.map(|v|if capacities[2]>0.0{1.0-v/capacities[2]}else{0.0}).unwrap_or(1.0)];
    // Encounter bodies are unowned; HOSTILE_TO_ALL is the brain's targeting policy.
    crate::services::combat::npc::restore(db,world,system,data,infinity_core::consts::OWNER_UNOWNED,id,position,health).await?;
    Ok(())
}

pub(super) fn static_ball(sde:&infinity_sde::Sde,id:i64,type_id:i32,pos:[f64;3],gate:bool)->Result<Ball,CallError> {
    let ty=sde.types.get(type_id).ok_or_else(||CallError::Internal(anyhow::anyhow!("Abyss scenery type missing")))?;
    let now=infinity_core::time::now_ms();
    Ok(Ball {id,type_id,owner_id:0,corp_id:0,alliance_id:0,char_id:None,mode:MODE_RIGID,
        radius:ty.radius.ok_or_else(||CallError::Internal(anyhow::anyhow!("Abyss scenery radius missing")))? as f32,
        signature_radius:None,mass:ty.mass.unwrap_or(0.0),max_vel:0.0,agility:0.0,speed_fraction:0.0,pos,vel:[0.0;3],old_pos:pos,old_vel:[0.0;3],
        segment_acceleration:None,goto:[0.0;3],follow_id:0,follow_range:0.0,free:false,global:false,massive:true,interactive:false,
        warp:Default::default(),last_ms:now,interpolation_anchor_ms:now,effect_stamp:0,cloak:0,cloak_until:0,health:[1.0;3],launcher:0,
        slim:if gate {vec![("isAbyssGateOpen",marshal::Value::Bool(false))]}else{Vec::new()}})
}

pub(crate) fn object_kind(kind:ObjectKind,ordinal:i64)->DurableKind {
    match kind {ObjectKind::Gate if ordinal==3=>DurableKind::EndGate,ObjectKind::Gate=>DurableKind::InnerGate,
        ObjectKind::Cache|ObjectKind::Extraction=>DurableKind::LootTarget,ObjectKind::Suppressor=>DurableKind::OptionalNpc,_=>DurableKind::Scenery}
}
