//! Spatially sampled environmental DBuffs for one leased room.
//! Uses the client's warfare-buff operands and the shared source skyline;
//! retained SDE projections supply radii and values. No private evaluator exists.
use std::collections::BTreeSet;
use infinity_core::{consts::dogma::{ATTR_MAX_RANGE, ATTR_WARFARE_BUFF_IDS, ATTR_WARFARE_BUFF_VALUES}, time::unix_ms_from_filetime_ceil};
use infinity_dogma::runtime::{RuntimeReceiverKey, RuntimeSourceKey, ABYSS_ENVIRONMENT_NAMESPACE};
use crate::{lua::content::abyssal::model::ObjectKind, space::{System, dbuff::TimedRuntimeInput}};
use super::Room;

#[derive(Default)]
pub(crate) struct State { active: BTreeSet<(i64, i64)>, scratch:Vec<i64> }

fn key(room: &Room, source: i64) -> RuntimeSourceKey {
    RuntimeSourceKey { producer: ABYSS_ENVIRONMENT_NAMESPACE, source_id: source, incarnation: room.generation as u64 }
}
fn receiver_key(s: &System, id: i64) -> RuntimeReceiverKey {
    if let Some(drone)=s.drone(id) {RuntimeReceiverKey::Drone {ship:drone.controller().unwrap_or(0),drone:id}} else {RuntimeReceiverKey::Ship(id)}
}

pub(crate) fn receiver(s: &mut System, room: &mut Room, id: i64) {
    let Some(position) = s.sample_position(id) else { return };
    let receiver = receiver_key(s, id);
    for slot in 0..room.plan.objects.len() {
        let plan = &room.plan.objects[slot];
        if !matches!(plan.kind, ObjectKind::Weather | ObjectKind::Cloud | ObjectKind::Pylon) { continue; }
        let source = room.scenery_ids[slot];
        let Some(projection) = room.content.types.get(&plan.type_id) else { continue };
        let attribute = |attr| projection.attributes.iter().find(|(id,_)| *id == attr).map(|(_,value)| *value);
        let range = attribute(ATTR_MAX_RANGE).unwrap_or(projection.radius);
        let inside = s.ball(source).is_some() && crate::space::dist(position, plan.position) <= range;
        let source_key = key(room, source);
        if inside && room.environment.active.insert((id,source)) {
            let inputs: Vec<_> = ATTR_WARFARE_BUFF_IDS.iter().zip(ATTR_WARFARE_BUFF_VALUES).filter_map(|(collection,value)| {
                let collection = attribute(*collection)?;
                if collection <= 0.0 { return None; }
                Some(TimedRuntimeInput { receiver, collection_id: collection as i32, source: source_key,
                    value: attribute(value)?, expires_at_ms: unix_ms_from_filetime_ceil(room.deadline) })
            }).collect();
            s.land_runtime_inputs(&inputs);
        } else if !inside && room.environment.active.remove(&(id,source)) {
            s.remove_runtime_source(receiver, source_key);
        }
    }
}

pub(crate) fn sample(s: &mut System, room: &mut Room) {
    let mut ids=std::mem::take(&mut room.environment.scratch);
    ids.clear();
    ids.extend(s.balls().filter(|ball|s.combat_membership_generation(ball.id).is_some()).map(|ball|ball.id));
    for id in ids.iter().copied() {receiver(s,room,id);}
    room.environment.scratch=ids;
}

pub(crate) fn remove_receiver(s: &mut System, room: &mut Room, id: i64) {
    let receiver = receiver_key(s,id);
    let sources: Vec<_> = room.environment.active.iter().filter_map(|(target,source)| (*target == id).then_some(*source)).collect();
    for source in sources {
        room.environment.active.remove(&(id,source));
        s.remove_runtime_source(receiver,key(room,source));
    }
}

pub(crate) fn remove_source(s: &mut System, room: &mut Room, source: i64) {
    let targets: Vec<_> = room.environment.active.iter().filter_map(|(target,id)| (*id == source).then_some(*target)).collect();
    for target in targets {
        room.environment.active.remove(&(target,source));
        s.remove_runtime_source(receiver_key(s,target),key(room,source));
    }
}
