//! Once-per-destiny-step boundary and absolute deadline damage.
//! The retained authored boundary table supplies distances and raw vectors;
//! shared fitted damage and accepted full loss own all health and death writes.
use infinity_core::time::filetime_from_unix_ms;
use infinity_service::facts::FactOrigin;
use crate::{services::combat::damage::{apply_damage_in_actor, DamageSource}, space::System};
use super::Room;

pub(crate) fn sample(s: &mut System, room: &Room) {
    let expired = filetime_from_unix_ms(s.now_ms()) >= room.deadline;
    let boundary = &room.content.definitions.boundary;
    for resident in room.residents.values() {
        let ship = resident.member.ship_id;
        if s.combat_membership_generation(ship) != Some(resident.combat_generation) { continue; }
        let Some(position) = s.sample_position(ship) else { continue };
        let radius = crate::space::len(position);
        let force = expired || radius >= boundary.lethal_radius;
        if !force && radius <= boundary.safe_radius { continue; }
        let raw = if force { [0.0;4] } else if radius <= boundary.warning_radius { boundary.warning_damage } else { boundary.outer_damage };
        let source = DamageSource { force_origin: Some(FactOrigin::Natural), ..DamageSource::default() };
        match apply_damage_in_actor(s,&room.db,s.system_id(),ship,raw,source,force) {
            Ok(Some((_,Some(receipt)))) => s.defer(async move {
                match receipt.await {
                    Ok(Ok(())) => {},
                    Ok(Err(error)) => tracing::warn!(?error,ship,"Abyss boundary loss settlement failed"),
                    Err(error) => tracing::warn!(?error,ship,"Abyss boundary loss worker stopped"),
                }
            }),
            Ok(_) => {},
            Err(error) => tracing::warn!(?error,ship,"Abyss boundary damage refused"),
        }
    }
}
