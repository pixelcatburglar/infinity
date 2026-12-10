//! SDE-filtered suppressor pulses on the ordinary area-damage engine.
//! `2759` is the SDE suppressor target list; exclusions are resolved by TypeLists.
//! Pulse time, range and damage are sampled from the resident fitted source.
use std::collections::BTreeMap;
use infinity_core::consts::dogma::{ATTR_MAX_RANGE,ATTR_DURATION,ATTR_EM_DAMAGE,ATTR_THERMAL_DAMAGE,ATTR_KINETIC_DAMAGE,ATTR_EXPLOSIVE_DAMAGE};
use infinity_service::facts::FactOrigin;
use crate::{space::System,lua::content::abyssal::model::ObjectKind,services::{effects::{aoe::{victims,DamageApplication}},combat::damage::area::apply_area_damage_in_actor}};
use super::Room;
/// SDE dogma attribute `suppressorTargetTypeList`.
const ATTR_SUPPRESSOR_TARGET_TYPE_LIST:i32=2759;
/// SDE effect `abyssalSuppressor`.
const EFFECT_ABYSSAL_SUPPRESSOR:i64=7057;

#[derive(Default)]
pub(crate) struct State { due:BTreeMap<i64,i64> }

pub(crate) fn sample(s:&mut System,room:&mut Room) {
    let Some(sde)=s.projection_sde.clone() else{return};
    for slot in 0..room.plan.objects.len() {
        let plan=&room.plan.objects[slot];
        if plan.kind!=ObjectKind::Suppressor {continue}
        let id=room.scenery_ids[slot];let now=s.now_ms();
        if room.suppressors.due.get(&id).is_some_and(|due|now<*due) {continue}
        let Some((range,cycle,list,raw))=s.with_combat_fit(id,|fit,key,_| {
            (fit.dogma.value(key,ATTR_MAX_RANGE),fit.dogma.value(key,ATTR_DURATION),fit.dogma.value(key,ATTR_SUPPRESSOR_TARGET_TYPE_LIST) as i64,
                [ATTR_EM_DAMAGE,ATTR_THERMAL_DAMAGE,ATTR_KINETIC_DAMAGE,ATTR_EXPLOSIVE_DAMAGE].map(|attr|fit.dogma.value(key,attr)))
        }) else{continue};
        room.suppressors.due.insert(id,now+cycle as i64);
        let Some(center)=s.sample_position(id) else{continue};
        let mut selected=victims(s,id,center,range);
        selected.retain(|(id,..)|s.ball(*id).and_then(|ball|sde.types.get(ball.type_id))
            .is_some_and(|ty|sde.typelists.contains(list,ty.type_id,ty.group_id,ty.category_id)));
        let facts=match s.prepare_body_combat_source(id,None,Some(EFFECT_ABYSSAL_SUPPRESSOR),Some(plan.type_id),FactOrigin::Natural,|_|true) {
            Ok(facts)=>facts,Err(error)=>{tracing::warn!(?error,id,"Abyss suppressor source refused");continue}
        };
        let completion=apply_area_damage_in_actor(s,&room.db,s.system_id(),plan.type_id,&mut selected,DamageApplication::Fixed(raw),facts,&sde,true);
        if !completion.attempt_finished {s.finish_combat_attempt(&facts)}
        if let Some(error)=completion.fatal.or(completion.first_error) {tracing::warn!(?error,id,"Abyss suppressor pulse refused")}
        if !completion.receipts.is_empty() {s.defer(async move {
            for receipt in completion.receipts {
                match receipt.await {Ok(Ok(()))=>{},Ok(Err(error))=>tracing::warn!(?error,"Abyss suppressor loss failed"),Err(error)=>tracing::warn!(?error,"Abyss suppressor loss worker stopped")}
            }
        });}
    }
}
