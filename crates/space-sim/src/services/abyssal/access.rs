//! Admission and gate authority for ordinary Abyss consumers.
//! Mirrors the client's error catalogue and game-mode hull lists. Actual map
//! ancestry, frozen membership and actor incarnations authorize reserved scenes.
use std::sync::Arc;
use infinity_service::{call::{CallError,db_err},identity::Identity};
use infinity_storage::dao::abyssal::{objects,members,runs,rooms,leases,types::{ObjectKind,MemberState}};
use crate::{db::Db,space::{World,System,MODE_WARP}};

/// `abyss/const.py`: the five reserved region records; system IDs alone grant no access.
const ABYSS_REGIONS:[i64;5]=[12000001,12000002,12000003,12000004,12000005];
pub(crate) fn reserved(sde:&infinity_sde::Sde,system:i64)->bool {
    sde.map.system(system).is_some_and(|row|row.region_id.is_some_and(|region|
        ABYSS_REGIONS.contains(&region)&&sde.map.region(region).is_some())
        &&row.constellation_id.is_some_and(|id|sde.map.constellation(id).is_some()))
}

pub(crate) async fn authorize_state(db:&Db,world:&World,identity:&Identity,system:i64,ship:i64)->Result<(),CallError> {
    if !reserved(world.sde(),system) {return Ok(())}
    let char_id=identity.char_id;
    let key=world.with(system,move|s|super::death::loss_key(s,ship).filter(|key|key.character_id==char_id)).await.flatten()
        .ok_or_else(||super::refusal(super::INVALID))?;
    let member=members::get(db,key.run_id,char_id).await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
    let lease=leases::list(db,key.run_id).await.map_err(db_err)?.into_iter().find(|lease|lease.system_id==system);
    if member.key().revision!=key.revision || member.state!=MemberState::Inside || member.ship_id!=ship
        || !lease.is_some_and(|lease|lease.generation==key.generation&&Some(lease.room)==member.room) {return Err(super::refusal(super::INVALID))}
    Ok(())
}

#[derive(Clone,Copy)]
pub(crate) enum GateKind {Entrance,Inner,End}

pub(crate) async fn activate(db:&Db,world:&Arc<World>,identity:&Identity,gate:i64,kind:GateKind)->Result<(),CallError> {
    let object=objects::get(db,gate).await.map_err(db_err)?.ok_or_else(||super::refusal(super::ENTRANCE_MISSING))?;
    let run=runs::get(db,object.run_id).await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
    let member=members::get(db,run.run_id,identity.char_id).await.map_err(db_err)?.ok_or_else(||super::refusal(super::NOT_SAME_FLEET))?;
    let (Some(source),Some(ship))=(identity.system_id,identity.ship_id) else{return Err(super::refusal(super::DOCKED))};
    if member.ship_id!=ship || member.generation!=run.generation || object.generation!=run.generation {return Err(super::refusal(super::INVALID))}
    let content=crate::lua::retained_abyssal(&run.content_version,&run.content_digest)?;
    let range=content.definitions.admission.gate_range;
    let character=identity.char_id;
    world.with(source,move|s| {
        check_ship(s,character,ship)?;
        if !matches!(kind,GateKind::Entrance) && !s.abyssal.as_ref().is_some_and(|room|room.gate_open()) {return Err(super::refusal(super::ENTRANCE_CLOSED))}
        let (Some(a),Some(b))=(s.sampled_ball(ship),s.sampled_ball(gate)) else{return Err(super::refusal(super::ENTRANCE_MISSING))};
        if crate::space::dist(a.pos,b.pos)-f64::from(a.radius)-f64::from(b.radius)>range {return Err(super::refusal(super::ENTRANCE_RANGE))}
        Ok(())
    }).await.ok_or_else(||super::refusal(super::INVALID))??;
    let room_rows=rooms::list(db,run.run_id).await.map_err(db_err)?;
    let plan:crate::lua::content::abyssal::model::RunPlan=serde_json::from_value(run.sampled_plan.clone()).map_err(|e|CallError::Internal(e.into()))?;
    let (destination,position,operation)=match kind {
        GateKind::Entrance if object.kind==ObjectKind::Entrance&&source==run.origin.system_id&&member.state==MemberState::Eligible=> {
            let room=room_rows.iter().find(|room|room.room==1).ok_or_else(||super::refusal(super::INVALID))?;
            (room.system_id,plan.rooms[0].arrival,super::transfer::Operation::Enter)
        },
        GateKind::Inner if object.kind==ObjectKind::InnerGate&&member.room==Some(object.room)&&object.room<3=> {
            let room=room_rows.iter().find(|room|room.room==object.room+1).ok_or_else(||super::refusal(super::INVALID))?;
            let origin=room_rows.iter().find(|room|room.room==object.room).ok_or_else(||super::refusal(super::INVALID))?;
            if origin.system_id!=source {return Err(super::refusal(super::INVALID))}
            (room.system_id,plan.rooms[object.room as usize].arrival,super::transfer::Operation::Inner{room:object.room,gate})
        },
        GateKind::End if object.kind==ObjectKind::EndGate&&member.room==Some(3)=> {
            if !room_rows.iter().any(|room|room.room==3&&room.system_id==source) {return Err(super::refusal(super::INVALID))}
            (run.origin.system_id,[run.origin.x,run.origin.y,run.origin.z],super::transfer::Operation::Return{gate})
        },
        _=>return Err(super::refusal(super::ENTRANCE_CLOSED)),
    };
    super::transfer::execute(db,world,identity,source,destination,position,super::transfer::Intent{key:member.key(),operation}).await?;
    Ok(())
}

pub(crate) fn check_ship(s:&mut System,character:i64,ship:i64)->Result<(),CallError> {
    let ball=s.pilot_ball(character).filter(|ball|ball.id==ship).ok_or_else(||super::refusal(super::SHIP_MISSING))?;
    if ball.mode==MODE_WARP {return Err(super::refusal(super::WARPING))}
    if crate::services::effects::active_cycle::mode_locked(s,ship)||crate::space::sovereignty::links::blocks(s,ship){return Err(super::refusal(super::INVALID))}
    if ball.cloak!=0 {return Err(super::refusal(super::CLOAKED))}
    if s.combat_phase(ship)!=Some(crate::space::combat::CombatPhase::Live) {return Err(super::refusal(super::INVALID))}
    if s.with_combat_fit(ship,|fit,key,_|fit.dogma.value(key,infinity_core::consts::dogma::ATTR_GATE_SCRAMBLE_STATUS)>0.0).unwrap_or(false) {return Err(super::refusal(super::SCRAMBLED))}
    Ok(())
}

pub(crate) fn suspect(content:&crate::lua::content::abyssal::model::CompiledAbyssContent,sde:&infinity_sde::Sde,system:i64,tier:i64)->Result<bool,CallError> {
    let security=sde.map.system(system).and_then(|system|system.security).ok_or_else(||super::refusal(super::INVALID))?;
    let deca=(security*10.0).round() as i64;
    let max=content.definitions.admission.maximum_tier_by_deca_security.get(&deca).copied().unwrap_or(content.definitions.admission.unrestricted_tier);
    if max==0&&tier>0 {return Err(super::refusal(super::SECURE_SYSTEM))}
    Ok(tier>max)
}
