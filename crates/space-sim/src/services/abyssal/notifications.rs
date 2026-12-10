//! Native Abyss location, timer and entrance scene publications.
//! `abyss/client/abyssal_service.py` consumes a string content ID, room ordinal,
//! optional graphic ID and the original FILETIME deadline. Ready never enters.
use marshal::Value;
use infinity_service::call::CallError;
use crate::space::{System,World};
use std::sync::Arc;

/// Client Crimewatch timer type for ordinary Abyss content.
const ABYSS_TIMER_TYPE:i64=11;

pub(crate) fn ready(s:&System,character:i64) {
    let Some(room)=&s.abyssal else{return};
    let Some(resident)=room.residents.get(&character) else{return};
    let nebula=s.sde().and_then(|sde|sde.map.system(s.system_id()).and_then(|system|system.region_id)
        .and_then(|region|sde.map.region(region)).and_then(|region|region.nebula_id));
    s.notify_pilot(character,"OnAbyssalLocationEntered",vec![Value::dict([
        ("content_id",Value::str(&room.content_id)),("nebula_graphic_id",nebula.map(Value::Int).unwrap_or(Value::None)),
        ("location_id",Value::Int(room.ordinal)),
        ("difficulty_tier",Value::Int(room.tier)),
    ])]);
    s.notify_pilot(character,"OnAddExpiryDurationForAbyssalContent",vec![Value::Int(room.deadline)]);
    let ship=resident.member.ship_id;
    let entries=s.runtime_collection_state(infinity_dogma::runtime::RuntimeReceiverKey::Ship(ship));
    s.notify_pilot(character,"OnDbuffUpdated",crate::services::effects::notify::command_burst_dbuff_updated(ship,&entries));
}

pub(crate) fn finished(s:&System,character:i64,content_id:&str) {
    s.notify_pilot(character,"OnAbyssalContentFinished",vec![Value::str(content_id),Value::Int(ABYSS_TIMER_TYPE)]);
}

pub(crate) async fn entrance(world:&Arc<World>,prepared:&super::entry::PreparedDeployment)->Result<(),CallError> {
    let system=prepared.run.origin.system_id;let pos=[prepared.run.origin.x,prepared.run.origin.y,prepared.run.origin.z];
    let mut ball=super::encounter::static_ball(world.sde(),prepared.entrance_id,prepared.content.definitions.admission.entrance_type,pos,true)?;
    ball.slim.extend([("gameModeID",Value::Int(prepared.run.mode_id)),("abyssFilamentTypeID",Value::Int(i64::from(prepared.filament.type_id)))]);
    let id=prepared.entrance_id;
    ball.slim.retain(|(key,_)|*key!="isAbyssGateOpen");ball.slim.push(("isAbyssGateOpen",Value::Bool(true)));
    world.add_npc_ship(system,ball).await.map_err(CallError::Internal)?;
    let run=prepared.run.run_id;let generation=prepared.run.generation;let db=world.db().clone();let world_ref=Arc::downgrade(world);
    let due=infinity_core::time::unix_ms_from_filetime_ceil(prepared.run.entrance_expires_at);
    world.with(system,move|s|s.schedule_at(due,move|s| {
        let Some(world)=world_ref.upgrade() else{return};
        s.defer(async move {
            if let Err(error)=super::evacuation::expire_entrance(&db,&world,run,generation,system,id).await {tracing::warn!(?error,run,"Abyss entrance expiry failed")}
        });
    })).await;
    Ok(())
}

/// Native Jump.py consumes exactly (destination system, optional nebula).
/// The retained scene hold is authored from the client's tunnel lead-in.
pub(crate) async fn departure(world:&Arc<World>,character:i64,ship:i64,source:i64,destination:i64,gate:i64,between:bool,delay_ms:i64)->Result<(),CallError> {
    let nebula=world.sde().map.system(destination).and_then(|system|system.region_id)
        .and_then(|region|world.sde().map.region(region)).and_then(|region|region.nebula_id);
    world.with(source,move|s| {
        if s.pilot_ball(character).is_none_or(|ball|ball.id!=ship){return Err(super::refusal(super::SHIP_MISSING))}
        if s.ball(gate).is_none(){return Err(super::refusal(super::ENTRANCE_MISSING))}
        s.notify_pilot(character,"OnJumpStarted",vec![Value::Int(gate),Value::Int(destination)]);
        s.command(ship,move|ball,stamp,_| {
            ball.stop();
            vec![crate::space::special_fx(stamp,ship,None,Some(gate),None,
                if between{"effects.JumpOutAbyssalBetween"}else{"effects.JumpOutAbyssal"},
                false,1,0,Value::Int(crate::space::SPECIAL_FX_UNSPECIFIED_DURATION),0,None,0,
                Value::tuple([Value::Int(destination),nebula.map(Value::Int).unwrap_or(Value::None)]))]
        });
        Ok(())
    }).await.ok_or_else(||super::refusal(super::INVALID))??;
    if !world.after(source,delay_ms as u64).await{return Err(super::refusal(super::INVALID))}
    Ok(())
}
