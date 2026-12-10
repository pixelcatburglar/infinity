//! Actor-local rolling damage caps and orbital reinforcement clamps.
//! `orbitalSkyhook/const.py` defines the damage window and operating states.
//! HP/resistance absorption remains the shared combat planner; these clamps run
//! before its fact reservation so journal damage exactly matches removed HP.
use crate::{space::System,services::combat::groups_health::Condition};
use infinity_core::consts::FILETIME_SECOND;

/// `orbitalSkyhook/const.py`: LIMIT_WINDOW_LENGTH in seconds.
const DAMAGE_WINDOW:usize=20;
#[derive(Clone)]
pub(crate) struct Budget {
    limits:[f64;3],slots:[[f64;3];DAMAGE_WINDOW],seconds:[i64;DAMAGE_WINDOW],pub(crate) last_hit:i64,
}
impl Budget {
    pub(crate) fn new(sde:&infinity_sde::Sde,type_id:i32)->Self {
        let limits=["shieldDamageLimit","armorDamageLimit","structureDamageLimit"].map(|name| {
            sde.dogma.attributes_by_name(name).next().and_then(|attr|sde.types.get(type_id)?.attribute(attr.attribute_id)).unwrap_or(0.0)
        });
        Self{limits,slots:[[0.0;3];DAMAGE_WINDOW],seconds:[0;DAMAGE_WINDOW],last_hit:0}
    }
    fn available(&self,at:i64,layer:usize)->f64 {
        if self.limits[layer]<=0.0 {return f64::INFINITY;}
        let second=at/FILETIME_SECOND;
        let spent:f64=self.slots.iter().zip(self.seconds).filter(|(_,s)|*s>second-DAMAGE_WINDOW as i64&&*s<=second).map(|(v,_)|v[layer]).sum();
        (self.limits[layer]*DAMAGE_WINDOW as f64-spent).max(0.0)
    }
    fn record(&mut self,at:i64,layers:[f64;3]) {
        let second=at/FILETIME_SECOND;
        let slot=second.rem_euclid(DAMAGE_WINDOW as i64) as usize;
        if self.seconds[slot]!=second {self.seconds[slot]=second;self.slots[slot]=[0.0;3];}
        for (total,value) in self.slots[slot].iter_mut().zip(layers) {*total+=value;}
        self.last_hit=at;
    }
}
impl System {
    pub(crate) fn skyhook_shield_frozen(&self,target:i64)->bool {
        self.skyhook_row(target).is_some_and(|row|row.item_id==target&&matches!(row.state.as_str(),"armor_reinforce"|"armor_vulnerable"|"hull_reinforce"|"hull_vulnerable"))
    }
    pub(crate) fn skyhook_damage_immune(&self,target:i64)->bool {
        let Some(row)=self.skyhook_row(target) else {return false;};
        if target!=row.item_id {return !row.active||!row.window_open||row.window_end.is_none_or(|end|infinity_core::time::filetime_from_unix_ms(self.now_ms())>=end);}
        matches!(row.state.as_str(),"armor_reinforce"|"hull_reinforce"|"deploying"|"unanchored"|"destroyed")
    }
    pub(crate) fn skyhook_clamp_plan(&self,target:i64,old:[f64;3],condition:&mut Condition,layers:&mut [f64;3],armor:&mut [f64;4],at:i64) {
        let Some(row)=self.skyhook_row(target) else {return;};
        let shield_only=target!=row.item_id||row.state=="shield_vulnerable";
        let budget=self.skyhooks.damage.get(&target);
        for layer in 0..3 {
            let limit=if shield_only&&layer>0 {0.0}else{budget.map_or(f64::INFINITY,|b|b.available(at,layer))};
            let accepted=layers[layer].min(limit);
            if layer==1&&layers[layer]>0.0 {let ratio=accepted/layers[layer];for value in &mut *armor {*value*=ratio;}}
            condition.now[layer]=old[layer]-accepted;
            layers[layer]=accepted;
        }
    }
    pub(crate) fn skyhook_last_hit(&self,item:i64)->Option<i64> {self.skyhooks.damage.get(&item).map(|b|b.last_hit).filter(|at|*at>0)}
    /// One accepted hit records the cap and queues at most one lifecycle edge.
    pub(crate) fn skyhook_hit(&mut self,target:i64,old:[f64;3],new:[f64;3],at:i64,source:&crate::services::combat::damage::DamageSource) {
        let Some(parent)=self.skyhook_parent(target) else {return;};
        let layers=std::array::from_fn(|i|(old[i]-new[i]).max(0.0));
        if layers.iter().all(|v|*v<=0.0) {return;}
        if let Some(budget)=self.skyhooks.damage.get_mut(&target) {budget.record(at,layers);}
        if target!=parent {return;}
        let Some(row)=self.skyhooks.rows.get_mut(&parent) else {return;};
        let next=if row.state=="shield_vulnerable"&&new[0]<=0.0 {Some("armor_reinforce")}
            else if row.state=="armor_vulnerable"&&new[1]<=0.0&&new[2]>0.0 {Some("hull_vulnerable")}
            else if row.repair_at.is_none()&&row.reinforced_until.is_none()&&new[2]>0.0 {Some(row.state.as_str())}else{None};
        let Some(state)=next.map(str::to_owned) else {return;};
        row.state=state.clone();
        if state=="armor_reinforce" {row.reinforced_until=Some(at+crate::services::skyhooks::deadlines::REINFORCE_SECONDS*FILETIME_SECOND);}
        else {row.repair_at=Some(at+crate::services::skyhooks::deadlines::REPAIR_SECONDS*FILETIME_SECOND);}
        let Some(world)=self.combat_world() else {return;};
        let entity=source.facts.map(|facts|facts.controller_entity().unwrap_or(facts.entity));
        let attack=crate::services::skyhooks::combat::Attack{character:source.attacker_id,corporation:entity.and_then(|e|e.corporation_id),alliance:entity.and_then(|e|e.alliance_id)};
        self.defer(async move {
            let resources=crate::services::skyhooks::model::Resources{db:world.db().clone(),sde:world.sde().clone(),world:world.clone()};
            if let Err(error)=crate::services::skyhooks::combat::transition(resources.clone(),parent,state,at,attack).await {
                tracing::warn!(?error,parent,"skyhook combat transition failed");
                if let Ok(Some(row))=infinity_storage::dao::skyhooks::read(&resources.db,parent).await {
                    if let Err(error)=crate::services::skyhooks::recovery::publish(&resources,&row).await {tracing::warn!(?error,parent,"skyhook combat rollback publication failed");}
                }
            }
        });
    }
    pub(crate) fn repair_skyhook(&mut self,item:i64) {
        // The shared health writer fences Live phase and revision, preserving
        // the resident lifetime and refusing a repair of pending first-lethal.
        if self.set_condition_fraction(item,1.0) {self.set_health(item,[1.0;3]);}
    }
}

#[cfg(all(test,feature="tests-services"))]
#[path="damage_tests.rs"]
mod tests;
