//! Cold physical skyhook projections, built from real positioned item rows.
//! SDE geometry and the normal condition loader supply combat and destiny data.
//! No per-timer database reads or synthetic inventory entities are used.
use std::sync::Arc;
use infinity_storage::{Executor,dao::{items::loading::ItemQuery,skyhooks::SkyhookRow}};
use infinity_service::{call::{CallError,db_err},items::load_items};
use infinity_sde::{Sde,space_components::skyhooks::{TYPE_SKYHOOK,TYPE_REAGENT_SILO}};
use crate::{services::{fit::Fit,combat::groups_health::Condition},space::{Ball,System,MODE_RIGID,WarpState,combat::law::LawInputs}};
use marshal::Value;

pub(crate) struct Entity { ball:Ball,condition:Condition,fit:Fit,law:Option<LawInputs> }
pub(crate) struct Prepared {row:SkyhookRow,entities:Vec<Entity>}
fn invalid()->CallError {db_err(anyhow::anyhow!("invalid physical skyhook projection"))}
pub(crate) async fn prepare(ex:&impl Executor,sde:&Arc<Sde>,mut row:SkyhookRow)->Result<Prepared,CallError> {
    row.alliance_id=infinity_storage::dao::alliances::live_corporation_alliance(ex,row.corporation_id).await.map_err(db_err)?.flatten();
    let mut entities=Vec::new();
    for (id,kind) in std::iter::once((row.item_id,TYPE_SKYHOOK)).chain(row.silo_id.map(|id|(id,TYPE_REAGENT_SILO))) {
        let item=load_items(ex,sde,ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next().ok_or_else(invalid)?;
        if item.type_id!=kind||item.owner_id!=row.corporation_id||item.location_id!=row.system_id||!item.singleton||item.quantity!=1 {return Err(invalid());}
        let ty=sde.types.get(kind).ok_or_else(invalid)?;
        let radius=ty.radius.filter(|v|v.is_finite()&&*v>0.0).ok_or_else(invalid)?;
        let mass=ty.fit_attribute(infinity_core::consts::dogma::ATTR_MASS).filter(|v|v.is_finite()&&*v>0.0).ok_or_else(invalid)?;
        let location=infinity_storage::dao::items::social::position(ex,id).await.map_err(db_err)?.ok_or_else(invalid)?;
        if location.location_id!=row.system_id {return Err(invalid());}
        let position=[location.x,location.y,location.z];
        let fit=Fit::for_space_type(sde.clone(),kind,Vec::new());
        let mut condition=crate::services::combat::prepare_condition_with_fit(ex,id,&fit.dogma).await?.into_condition();
        if kind==TYPE_SKYHOOK {
            if matches!(row.state.as_str(),"armor_reinforce"|"armor_vulnerable"|"hull_vulnerable") {condition.now[0]=0.0;}
            if row.state=="hull_vulnerable" {condition.now[1]=0.0;}
        }
        let fractions=std::array::from_fn(|i|if condition.stats.max[i]>0.0 {condition.now[i]/condition.stats.max[i]}else{0.0});
        let now=infinity_core::time::now_ms();
        let mut ball=Ball{id,type_id:kind,owner_id:row.corporation_id,corp_id:row.corporation_id,alliance_id:row.alliance_id.unwrap_or(-1),char_id:None,
            signature_radius:Some(fit.dogma.value(infinity_dogma::Key::Ship,infinity_core::consts::dogma::ATTR_SIGNATURE_RADIUS)),mode:MODE_RIGID,radius:radius as f32,mass,max_vel:0.0,agility:1.0,speed_fraction:0.0,
            pos:position,vel:[0.0;3],old_pos:position,old_vel:[0.0;3],segment_acceleration:None,goto:[0.0;3],follow_id:0,follow_range:0.0,free:false,
            global:kind==TYPE_SKYHOOK&&sde.space_components.skyhook(kind).is_some_and(|d|d.global),massive:kind==TYPE_SKYHOOK,interactive:false,warp:WarpState::default(),last_ms:now,interpolation_anchor_ms:now,
            effect_stamp:0,cloak:0,cloak_until:0,health:fractions,launcher:0,slim:Vec::new()};
        if kind==TYPE_SKYHOOK {
            ball.slim=vec![("planetID",Value::Int(row.planet_id)),("skyhook_state",Value::Int(crate::services::skyhooks::components::state(&row))),
                ("reagentSiloItemID",row.silo_id.map(Value::Int).unwrap_or(Value::None)),("component_activate",Value::tuple([Value::Bool(row.active),row.activation_at.map(Value::Int).unwrap_or(Value::None)]))];
        } else {
            ball.slim=vec![("parentID",Value::Int(row.item_id)),("component_skyhookReagentSilo_skyhookID",Value::Int(row.item_id)),
                ("component_linkWithShip",super::links::slim(&row,false))];
        }
        entities.push(Entity{ball,condition,fit,law:None});
    }
    Ok(Prepared{row,entities})
}
impl Prepared {
    pub(crate) async fn bind_law(&mut self,world:&crate::space::World,cold:&crate::services::crimewatch::law::LawCold)->Result<(),CallError> {
        for entity in &mut self.entities {entity.law=Some(crate::services::ship::balls::law_inputs(world,entity.ball.owner_id,entity.ball.type_id,cold).await?);}
        Ok(())
    }
    pub(crate) fn install(self,actor:&mut System)->Result<(),CallError> {
        for entity in self.entities {
            let id=entity.ball.id;
            if actor.contains(id) {continue;}
            let budget=super::damage::Budget::new(actor.sde().ok_or_else(invalid)?,entity.ball.type_id);
            actor.skyhooks.damage.insert(id,budget);
            actor.add_persistent_ship(entity.ball);
            actor.install_condition(id,entity.condition,entity.fit);
            let law=entity.law.ok_or_else(invalid)?;
            let generation=actor.combat_membership_generation(id).ok_or_else(invalid)?;
            if !actor.bind_cold_law(id,generation,law) {return Err(invalid());}
        }
        actor.update_skyhook(self.row);
        Ok(())
    }
}
