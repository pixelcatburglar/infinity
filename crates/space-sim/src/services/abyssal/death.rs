//! Feature extension to the existing accepted NPC and full-player-loss transactions.
//! Cache death materializes its already sampled cargo once in ordinary inventory;
//! pickup, capacity and ownership use the existing inventory service unchanged.
use std::sync::Arc;
use infinity_service::call::{CallError,db_err};
use infinity_storage::{Executor,dao::{abyssal::{objects,members,runs,rooms,types::{Object,ObjectKind,MemberKey}},items::{creation,npc_loot,loading::GameItem},industry}};
use infinity_core::consts::{TYPE_CARGO_CONTAINER,FLAG_CARGO};
use crate::{space::{System,World},db::outbox::Outbox,lua::content::abyssal::model::RunPlan};

pub(crate) fn loss_key(s:&System,ship:i64)->Option<MemberKey> {
    let resident=s.abyssal.as_ref().and_then(|room|room.residents.values().find(|resident|resident.member.ship_id==ship
        &&s.combat_membership_generation(ship)==Some(resident.combat_generation))).map(|resident|resident.member.key());
    resident.or_else(||s.abyssal_arrivals.get(&ship).filter(|(_,generation)|s.combat_membership_generation(ship)==Some(*generation)).map(|(key,_)|*key))
}

pub(crate) fn arriving(s:&mut System,intent:&super::transfer::Intent) {
    if let Some(key)=intent.arrival_key() {
        if let Some(generation)=s.combat_membership_generation(key.ship_id) {s.abyssal_arrivals.insert(key.ship_id,(key,generation));}
    }
}

pub(crate) async fn member_lost_in(ex:&(impl Executor+?Sized),key:MemberKey,at:i64)->Result<(),CallError> {
    members::lose(ex,key,at).await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
    Ok(())
}

pub(crate) async fn accepted_in<E:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<E>,world:&Arc<World>,object:&Object)->Result<Object,CallError> {
    let at=infinity_core::time::filetime_now();
    let mut object=objects::accepted_death(ex,object.object_id,object.run_id,object.room,object.generation,object.revision,at)
        .await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
    if object.kind!=ObjectKind::LootTarget {return Ok(object)}
    object=objects::claim_loot(ex,object.object_id,object.run_id,object.room,object.generation,object.revision,at)
        .await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
    let run=runs::get(ex,object.run_id).await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
    let plan:RunPlan=serde_json::from_value(run.sampled_plan).map_err(|e|CallError::Internal(e.into()))?;
    let room_plan=plan.rooms.iter().find(|plan|plan.ordinal==object.room).ok_or_else(||super::refusal(super::INVALID))?;
    let all=objects::list(ex,object.run_id).await.map_err(db_err)?;
    let ids:Vec<_>=all.iter().filter(|entry|entry.room==object.room).map(|entry|entry.object_id).collect();
    let slot=ids.iter().position(|id|*id==object.object_id).and_then(|index|index.checked_sub(room_plan.npcs.len()))
        .ok_or_else(||CallError::Internal(anyhow::anyhow!("Abyss loot object outside frozen plan")))?;
    let loot_plan=room_plan.objects.get(slot).ok_or_else(||super::refusal(super::INVALID))?;
    let room=rooms::list(ex,object.run_id).await.map_err(db_err)?.into_iter().find(|room|room.room==object.room)
        .ok_or_else(||super::refusal(super::INVALID))?;
    let container=creation::positioned(ex,TYPE_CARGO_CONTAINER,run.owner_id,room.system_id,loot_plan.position).await.map_err(db_err)?;
    let count=loot_plan.loot.iter().filter(|loot|loot.blueprint.is_none()).count() as i64;
    let mut ids=npc_loot::reserve_ids(ex,count).await.map_err(db_err)?.into_iter();
    for loot in &loot_plan.loot {
        if let Some(copy)=&loot.blueprint {
            let id=industry::insert_copy(ex,loot.type_id,run.owner_id,container,FLAG_CARGO,loot.quantity).await.map_err(db_err)?;
            industry::set_blueprint(ex,id,i32::try_from(copy.material_efficiency).map_err(|e|CallError::Internal(e.into()))?,
                i32::try_from(copy.time_efficiency).map_err(|e|CallError::Internal(e.into()))?,i32::try_from(copy.runs).map_err(|e|CallError::Internal(e.into()))?).await.map_err(db_err)?;
        } else {
            let id=ids.next().ok_or_else(||CallError::Internal(anyhow::anyhow!("reserved Abyss cargo identity missing")))?;
            npc_loot::insert_taken_slice(ex,&GameItem {item_id:id,type_id:loot.type_id,owner_id:run.owner_id,location_id:container,flag_id:FLAG_CARGO,
                quantity:loot.quantity,singleton:false,custom_info:None,binding_owner:None}).await.map_err(db_err)?;
        }
    }
    outbox.persistent_debris(world.clone(),room.system_id,container);
    Ok(object)
}
