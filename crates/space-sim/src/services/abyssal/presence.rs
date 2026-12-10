//! Retained offline danger and exact same-instance reconnection.
//! Presence calls this before ordinary cold reconciliation and restoration cloak.
//! No ship, fit, condition, ammunition, heat or deadline is loaded or reset here.
use infinity_service::{call::CallError,identity::Identity};
use crate::space::{System,World};

pub(crate) async fn retained(world:&World,character:i64,ship:i64,system:i64)->bool {
    world.with(system,move|s| {
        super::death::loss_key(s,ship).is_some_and(|key|key.character_id==character)&&s.ball(ship).is_some()
    }).await.unwrap_or(false)
}

/// The shared presence checkpoint owns durability and transport cleanup; only
/// the matching old transport may detach this resident's notification binding.
pub(crate) fn detach(s:&mut System,character:i64,session:Option<i64>)->bool {
    if s.abyssal_arrivals.iter().any(|(ship,(key,generation))|key.character_id==character&&s.combat_membership_generation(*ship)==Some(*generation)){return true}
    let Some(room)=&mut s.abyssal else{return false};
    let Some(resident)=room.residents.get_mut(&character) else{return false};
    if resident.transport.is_some()&&resident.transport!=session{return false}
    resident.transport=None;
    true
}

pub(crate) async fn ready(world:&World,identity:&Identity)->Result<(),CallError> {
    let (Some(system),Some(ship))=(identity.system_id,identity.ship_id) else{return Err(super::refusal(super::INVALID))};
    let character=identity.char_id;
    let session=world.online_session(character).map(|online|online.session_id).ok_or_else(||super::refusal(super::INVALID))?;
    world.with(system,move|s| {
        let generation=s.combat_membership_generation(ship).ok_or_else(||super::refusal(super::INVALID))?;
        let room=s.abyssal.as_mut().ok_or_else(||super::refusal(super::INVALID))?;
        let resident=room.residents.get_mut(&character).ok_or_else(||super::refusal(super::INVALID))?;
        if resident.member.ship_id!=ship||resident.combat_generation!=generation{return Err(super::refusal(super::INVALID))}
        resident.transport=Some(session);
        super::notifications::ready(s,character);
        Ok(())
    }).await.ok_or_else(||super::refusal(super::INVALID))?
}
