//! Live reagent-silo links and actor-timer completion proofs.
//! `linkWithShip.py` reads the four-field component tuple. Movement, cloak,
//! warp, disappearance, window expiry and membership changes cancel the link.
//! Repeating checks touch only actor memory; the one terminal calls the worker.
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
use infinity_core::time::{filetime_from_unix_ms,MILLISECONDS_PER_SECOND};
use infinity_storage::dao::skyhooks::SkyhookRow;
use infinity_dogma::runtime::{RuntimeSourceKey,RuntimeReceiverKey,RuntimeProducerNamespace};
use crate::space::{System,MODE_WARP,combat::CombatPhase,dbuff::TimedRuntimeInput};
use marshal::Value;

/// Actor namespace allocation, not a gameplay tuning parameter.
const LINK_NAMESPACE:RuntimeProducerNamespace=RuntimeProducerNamespace::new(7);
/// The published actor timer cadence; shared destiny millisecond unit.
const CHECK_MS:u64=MILLISECONDS_PER_SECOND as u64;
#[derive(Clone)]
pub(crate) struct Link {
    pub parent:i64,pub silo:i64,pub character:i64,pub ship:i64,pub corporation:i64,pub membership:u64,
    pub started:i64,pub complete:i64,pub window_generation:i64,pub range:f64,
    pub live:Arc<AtomicBool>,pub pending:bool,pub dbuffs:Vec<(i32,f64)>,
}
impl Link {
    pub(crate) fn source(&self)->RuntimeSourceKey {RuntimeSourceKey{producer:LINK_NAMESPACE,source_id:self.silo,incarnation:self.started as u64}}
}
/// Component link-state identifiers from common/components/linkWithShip.py.
pub(crate) fn slim(row:&SkyhookRow,completed:bool)->Value {
    Value::tuple([Value::Int(row.deployed_at),Value::Int(if completed {3} else if row.link_ship.is_some(){2}else if row.window_open{1}else{4}),
        row.link_complete.map(Value::Int).unwrap_or(Value::None),row.link_ship.map(Value::Int).unwrap_or(Value::None)])
}
impl System {
    pub(crate) fn skyhook_link_admission(&self,parent:i64,silo:i64,character:i64,ship:i64,range:f64)->Option<(u64,[f64;3])> {
        let row=self.skyhooks.rows.get(&parent)?;
        let now=filetime_from_unix_ms(self.now_ms());
        if !row.active||!row.window_open||row.silo_id!=Some(silo)||row.window_end.is_none_or(|end|now>=end)
            ||self.skyhooks.links.contains_key(&parent)||self.skyhooks.links.values().any(|l|l.ship==ship) {return None;}
        let source=self.sampled_ball(ship)?;
        let target=self.sampled_ball(silo)?;
        let gap=crate::space::dist(source.pos,target.pos)-f64::from(source.radius)-f64::from(target.radius);
        if source.char_id!=Some(character)||self.pilot_ball(character).is_none_or(|b|b.id!=ship)||source.cloak!=0||source.mode==MODE_WARP
            ||self.combat_phase(ship)!=Some(CombatPhase::Live)||!gap.is_finite()||gap.max(0.0)>range {return None;}
        Some((self.combat_membership_generation(ship)?,source.pos))
    }
    pub(crate) fn install_skyhook_link(&mut self,link:Link)->bool {
        if self.skyhook_link_admission(link.parent,link.silo,link.character,link.ship,link.range).is_none_or(|(g,_)|g!=link.membership) {return false;}
        let expiry=infinity_core::time::unix_ms_from_filetime_ceil(link.complete);
        let inputs:Vec<_>=link.dbuffs.iter().map(|&(collection_id,value)|TimedRuntimeInput{receiver:RuntimeReceiverKey::Ship(link.ship),collection_id,
            source:link.source(),value,expires_at_ms:expiry}).collect();
        if self.land_runtime_inputs(&inputs)!=inputs.len() {self.remove_runtime_source(RuntimeReceiverKey::Ship(link.ship),link.source());return false;}
        let parent=link.parent;
        if let Some(row)=self.skyhooks.rows.get_mut(&parent) {row.link_character=Some(link.character);row.link_ship=Some(link.ship);row.link_started=Some(link.started);row.link_complete=Some(link.complete);}
        self.skyhooks.links.insert(parent,link);
        self.publish_skyhook_link(parent,false);
        self.schedule(CHECK_MS,move |s|s.check_skyhook_link(parent));
        true
    }
    pub(crate) fn skyhook_link_proof(&self,parent:i64,started:i64)->Option<Link> {
        let link=self.skyhooks.links.get(&parent)?;
        (link.started==started&&self.valid_skyhook_link(link)).then(||link.clone())
    }
    fn valid_skyhook_link(&self,link:&Link)->bool {
        let Some(row)=self.skyhooks.rows.get(&link.parent) else {return false;};
        let now=filetime_from_unix_ms(self.now_ms());
        let Some((ship,silo))=self.sampled_ball(link.ship).zip(self.sampled_ball(link.silo)) else {return false;};
        let gap=crate::space::dist(ship.pos,silo.pos)-f64::from(ship.radius)-f64::from(silo.radius);
        link.live.load(Ordering::Acquire)&&row.active&&row.window_open&&row.window_generation==link.window_generation&&row.corporation_id==link.corporation
            &&row.window_end.is_some_and(|end|now<end)&&self.combat_membership_generation(link.ship)==Some(link.membership)
            &&self.pilot_ball(link.character).is_some_and(|b|b.id==link.ship)&&self.combat_phase(link.ship)==Some(CombatPhase::Live)
            &&ship.cloak==0&&ship.mode!=MODE_WARP&&gap.is_finite()&&gap.max(0.0)<=link.range
    }
    fn check_skyhook_link(&mut self,parent:i64) {
        let Some(link)=self.skyhooks.links.get(&parent).cloned() else {return;};
        if !self.valid_skyhook_link(&link) {self.cancel_skyhook_link(parent,true);return;}
        if link.pending {return;}
        if filetime_from_unix_ms(self.now_ms())>=link.complete {
            if let Some(current)=self.skyhooks.links.get_mut(&parent) {current.pending=true;}
            let Some(world)=self.combat_world() else {self.cancel_skyhook_link(parent,true);return;};
            let system=self.system_id();
            self.defer(async move {
                let resources=crate::services::skyhooks::model::Resources{db:world.db().clone(),sde:world.sde().clone(),world:world.clone()};
                if let Err(error)=crate::services::skyhooks::theft::complete(&resources,link).await {
                    tracing::warn!(?error,parent,"skyhook theft completion refused");
                    world.post(system,move |s|s.cancel_skyhook_link(parent,true));
                }
            });
        } else {self.schedule(CHECK_MS,move |s|s.check_skyhook_link(parent));}
    }
    fn publish_skyhook_link(&mut self,parent:i64,completed:bool) {
        if let Some(row)=self.skyhooks.rows.get(&parent) {if let Some(silo)=row.silo_id {let value=slim(row,completed);self.publish_slim_field(silo,"component_linkWithShip",Some(value));}}
    }
    pub(crate) fn cancel_skyhook_link(&mut self,parent:i64,persist:bool) {
        let Some(link)=self.skyhooks.links.remove(&parent) else {return;};
        link.live.store(false,Ordering::Release);
        self.remove_runtime_source(RuntimeReceiverKey::Ship(link.ship),link.source());
        if let Some(row)=self.skyhooks.rows.get_mut(&parent) {crate::services::skyhooks::theft::clear(row);}
        self.publish_skyhook_link(parent,false);
        if persist {if let Some(world)=self.combat_world() {self.defer(async move {
            let resources=crate::services::skyhooks::model::Resources{db:world.db().clone(),sde:world.sde().clone(),world:world.clone()};
            if let Err(error)=crate::services::skyhooks::theft::cancel(&resources,parent,link.started).await {tracing::warn!(?error,parent,"skyhook link cancellation failed");}
        });}}
    }
    /// Called by actual movement/warp/cloak adapters before they change the ship.
    pub(crate) fn break_skyhook_links(&mut self,ship:i64) {
        let parent=self.skyhooks.links.values().find(|link|link.ship==ship).map(|link|link.parent);
        if let Some(parent)=parent {self.cancel_skyhook_link(parent,true);}
    }
}
