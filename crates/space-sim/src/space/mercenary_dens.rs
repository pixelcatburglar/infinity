//! Personal mercenary-den balls and actor-local combat lifecycle admission.
//! Mirrors spacecomponents/client/components/{mercenaryDen,activate,reinforce}.py.
//! Positioned inventory and persisted lifecycle supply cold projections; fitted
//! HP, regeneration, remote repairs and dirty snapshots use shared combat state.
use std::{collections::HashMap,sync::Arc};
use infinity_storage::{Executor,dao::{mercenary_dens::Row,items::loading::ItemQuery}};
use infinity_service::{call::{CallError,db_err},items::load_items};
use crate::{space::{System,Ball,MODE_RIGID,WarpState},services::{fit::Fit,combat::groups_health::Condition}};
use marshal::Value;
mod patrol;

/// Percentage representation of the SDE emitAttack shield threshold.
const PERCENT:f64=100.0;
/// Patch 22.02: extraction requires strictly more than half shield HP.
pub(crate) const EXTRACTION_SHIELD_THRESHOLD:f64=0.5;
#[derive(Default)]
pub(crate) struct State {
    rows:HashMap<i64,Row>,last_notice:HashMap<i64,i64>,
    emit_attack:HashMap<i64,infinity_sde::space_components::mercenary_dens::EmitAttackDefinition>,
    policies:HashMap<i64,Arc<crate::lua::content::mercenary_dens::Policy>>,
    responses:HashMap<i64,patrol::Response>,
    pending_guards:std::collections::HashSet<i64>,
}
pub(crate) struct Prepared {row:Row,ball:Ball,fit:Fit,condition:Condition,policy:Arc<crate::lua::content::mercenary_dens::Policy>,emit_attack:infinity_sde::space_components::mercenary_dens::EmitAttackDefinition,law:Option<crate::space::combat::law::LawInputs>}
fn invalid()->CallError {db_err(anyhow::anyhow!("invalid mercenary den physical projection"))}
fn active(row:&Row)->bool {infinity_core::time::filetime_now()>=row.activation_at}
fn activation(row:&Row)->Value {let is_active=active(row);Value::tuple([Value::Bool(is_active),if is_active {Value::None}else{Value::Int(row.activation_at)}])}
fn reinforcement(row:&Row)->Value {Value::tuple([Value::Bool(row.reinforced_until.is_some()),row.reinforced_until.map(Value::Int).unwrap_or(Value::None)])}

pub(crate) async fn prepare(ex:&impl Executor,sde:&Arc<infinity_sde::Sde>,row:Row)->Result<Prepared,CallError> {
    let item=load_items(ex,sde,ItemQuery::Id(row.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(invalid)?;
    if item.type_id!=row.type_id||item.owner_id!=row.owner_id||item.location_id!=row.system_id||!item.singleton||item.quantity!=1 {return Err(invalid());}
    let ty=sde.types.get(row.type_id).ok_or_else(invalid)?;
    let radius=ty.radius.filter(|v|v.is_finite()&&*v>0.0).ok_or_else(invalid)?;
    let mass=ty.fit_attribute(infinity_core::consts::dogma::ATTR_MASS).filter(|v|v.is_finite()&&*v>0.0).ok_or_else(invalid)?;
    let location=infinity_storage::dao::items::social::position(ex,row.item_id).await.map_err(db_err)?.ok_or_else(invalid)?;
    if location.location_id!=row.system_id {return Err(invalid());}
    let character=infinity_storage::dao::characters::ship::current(ex,row.owner_id).await.map_err(db_err)?.ok_or_else(invalid)?;
    let fit=Fit::for_space_type(sde.clone(),row.type_id,Vec::new());
    let condition=crate::services::combat::prepare_condition_with_fit(ex,row.item_id,&fit.dogma).await?.into_condition();
    let fractions=std::array::from_fn(|i|if condition.stats.max[i]>0.0 {condition.now[i]/condition.stats.max[i]}else{0.0});
    let now=infinity_core::time::now_ms();let position=[location.x,location.y,location.z];
    let ball=Ball{id:row.item_id,type_id:row.type_id,owner_id:row.owner_id,corp_id:character.corporation,alliance_id:character.alliance.unwrap_or(-1),char_id:None,
        signature_radius:Some(fit.dogma.value(infinity_dogma::Key::Ship,infinity_core::consts::dogma::ATTR_SIGNATURE_RADIUS)),mode:MODE_RIGID,radius:radius as f32,mass,max_vel:0.0,agility:1.0,speed_fraction:0.0,
        pos:position,vel:[0.0;3],old_pos:position,old_vel:[0.0;3],segment_acceleration:None,goto:[0.0;3],follow_id:0,follow_range:0.0,free:false,global:false,massive:true,interactive:false,warp:WarpState::default(),last_ms:now,interpolation_anchor_ms:now,
        effect_stamp:0,cloak:0,cloak_until:0,health:fractions,launcher:0,slim:vec![("planetID",Value::Int(row.planet_id)),("skyhookID",Value::Int(row.skyhook_id)),("component_activate",activation(&row)),("component_reinforce",reinforcement(&row))]};
    let policy=crate::lua::retained_mercenary_dens(&row.content_version)?;
    let emit_attack=*sde.space_components.mercenary_den(row.type_id).ok_or_else(invalid)?;
    Ok(Prepared{row,ball,fit,condition,policy,emit_attack,law:None})
}
impl Prepared {
    pub(crate) async fn bind_law(&mut self,world:&crate::space::World,cold:&crate::services::crimewatch::law::LawCold)->Result<(),CallError> {
        self.law=Some(crate::services::ship::balls::law_inputs(world,self.row.owner_id,self.row.type_id,cold).await?);Ok(())
    }
    pub(crate) fn install(self,actor:&mut System)->Result<(),CallError> {
        let id=self.row.item_id;
        if !actor.contains(id) {
            actor.add_persistent_ship(self.ball);actor.install_condition(id,self.condition,self.fit);
            let generation=actor.combat_membership_generation(id).ok_or_else(invalid)?;
            if !actor.bind_cold_law(id,generation,self.law.ok_or_else(invalid)?) {return Err(invalid());}
        }
        actor.set_mercenary_den_policy(id,self.policy);
        actor.mercenary_dens.emit_attack.insert(id,self.emit_attack);
        actor.update_mercenary_den(self.row);Ok(())
    }
}
impl System {
    pub(crate) fn mercenary_den(&self,item:i64)->Option<&Row> {self.mercenary_dens.rows.get(&item)}
    pub(crate) fn set_mercenary_den_policy(&mut self,item:i64,policy:Arc<crate::lua::content::mercenary_dens::Policy>) {self.mercenary_dens.policies.insert(item,policy);}
    pub(crate) fn update_mercenary_den(&mut self,row:Row) {
        let item=row.item_id;
        if self.mercenary_den(item).is_some_and(|old|old.revision>row.revision) {return;}
        if self.mercenary_den(item).is_some_and(|old|old.reinforced_until.is_some()&&row.reinforced_until.is_none()) {self.clear_den_patrol(item);}
        self.publish_slim_field(item,"component_activate",Some(activation(&row)));
        self.publish_slim_field(item,"component_reinforce",Some(reinforcement(&row)));
        self.mercenary_dens.rows.insert(item,row);
    }
    pub(crate) fn remove_mercenary_den(&mut self,item:i64) {
        self.clear_den_patrol(item);self.mercenary_dens.responses.remove(&item);self.mercenary_dens.policies.remove(&item);
        self.mercenary_dens.rows.remove(&item);self.mercenary_dens.last_notice.remove(&item);self.mercenary_dens.emit_attack.remove(&item);self.destroy_ball(item);
    }
    pub(crate) fn mercenary_den_immune(&self,item:i64)->bool {
        self.mercenary_dens.pending_guards.contains(&item)||self.mercenary_den(item).is_some_and(|row|!active(row)||row.reinforced_until.is_some())
    }
    pub(crate) fn mercenary_den_clamp(&self,item:i64,old:[f64;3],condition:&mut Condition,layers:&mut [f64;3],armor:&mut [f64;4]) {
        if self.mercenary_den(item).is_some_and(|row|!row.reinforced)&&condition.now[0]<=0.0 {
            condition.now[1]=old[1];condition.now[2]=old[2];layers[1]=0.0;layers[2]=0.0;*armor=[0.0;4];
        }
    }
    pub(crate) fn mercenary_den_hit(&mut self,item:i64,new:[f64;3],at:i64,source:&crate::services::combat::damage::DamageSource) {
        let Some(row)=self.mercenary_dens.rows.get_mut(&item) else {return;};
        let reinforce=!row.reinforced&&new[0]<=0.0;
        if reinforce {row.reinforced=true;row.reinforced_until=Some(at);}
        let fractions=self.combat_health_scalars(item).map_or([0.0;3],|(max,_)|std::array::from_fn(|layer|if max[layer]>0.0 {(new[layer]/max[layer]).clamp(0.0,1.0)}else{0.0}));
        let attacked=self.mercenary_dens.emit_attack.get(&item).is_some_and(|definition|fractions[0]*PERCENT<definition.shield_percent
            &&self.mercenary_dens.last_notice.get(&item).is_none_or(|last|at.saturating_sub(*last)>=infinity_core::time::filetime_ticks_from_seconds(definition.frequency_seconds)));
        if attacked {self.mercenary_dens.last_notice.insert(item,at);}
        let response=self.den_patrol_attack(item,source.attacker_id);
        if !reinforce&&!attacked&&!response {return;}
        let Some(world)=self.combat_world() else {return;};
        let attacker=source.attacker_id;
        let system=self.id;
        self.defer(async move {
            let resources=crate::services::mercenary_dens::model::Resources{db:world.db().clone(),sde:world.sde().clone(),world:world.clone()};
            let lifecycle=reinforce||response;
            let result=if lifecycle {crate::services::mercenary_dens::combat::transition(resources.clone(),item,at,attacker,reinforce,attacked,response).await}
                else {crate::services::mercenary_dens::combat::attack_notice(resources.clone(),item,attacker,fractions).await};
            if let Err(error)=result {
                tracing::warn!(?error,item,"mercenary den combat publication failed");
                if lifecycle {
                    if let Ok(Some(row))=infinity_storage::dao::mercenary_dens::get(&resources.db,item).await {
                        if let Err(error)=crate::services::mercenary_dens::recovery::publish(&resources,&row).await {tracing::warn!(?error,item,"mercenary den rollback publication failed");}
                    }
                    resources.world.with(system,move |s|s.cancel_unproduced_den_patrol(item)).await;
                }
            }
        });
    }
}

impl crate::space::World {
    pub(crate) async fn add_pending_den_guard(&self,system:i64,ball:Ball)->anyhow::Result<()> {
        let prepared=crate::space::ship_cosmetics::PreparedSkin::npc(&ball);
        self.deliver_ship(system,ball,Some(prepared),true).await
    }
}
