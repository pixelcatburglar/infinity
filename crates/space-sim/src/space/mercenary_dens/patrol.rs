//! Seneschal defensive response through ordinary NPC brains and spawn groups.
//! The versioned private server formation supplements the published type's
//! patrol description. Only accepted attackers enter its aggressor set; no
//! autonomous attacks on bystanders or per-hit replenishment are introduced.
//! NPCs are transient combatants: expiry of reinforcement, den loss and system
//! unload clear them, and cold recovery never resurrects the response fleet.
use std::collections::HashSet;
use crate::space::System;
#[derive(Default)]
pub(super) struct Response {attackers:HashSet<i64>,members:Vec<i64>,closed:bool}
impl System {
    pub(super) fn den_patrol_attack(&mut self,item:i64,attacker:Option<i64>)->bool {
        let Some(attacker)=attacker else {return false;};
        let Some(row)=self.mercenary_den(item) else {return false;};
        if row.owner_id==attacker {return false;}
        let first=!self.mercenary_dens.responses.contains_key(&item);
        if first&&row.patrol_triggered {return false;}
        if !self.mercenary_dens.policies.get(&item).is_some_and(|policy|policy.patrols.iter().any(|patrol|patrol.den_type==row.type_id)) {return false;}
        let active=row.patrol_triggered;
        let response=self.mercenary_dens.responses.entry(item).or_default();
        if response.closed {return false;}
        let members=if response.attackers.insert(attacker)&&active {std::mem::take(&mut response.members)}else{Vec::new()};
        for &member in &members {self.add_aggressor(member,attacker);}
        if !members.is_empty() {if let Some(response)=self.mercenary_dens.responses.get_mut(&item) {response.members=members;}}
        first
    }
    pub(crate) fn launch_den_patrol(&mut self,item:i64) {
        let Some(row)=self.mercenary_den(item) else {return;};
        let type_id=row.type_id;
        let Some(policy)=self.mercenary_dens.policies.get(&item).cloned() else {return;};
        let Some(ball)=self.sampled_ball(item) else {return;};
        let Some(token)=self.capture_ball(item) else {return;};
        let Some(world)=self.combat_world() else {return;};
        let system=self.id;
        self.defer(async move {
            let Some(profile)=policy.patrols.iter().find(|patrol|patrol.den_type==type_id) else {
                world.with(system,move |s|s.cancel_unproduced_den_patrol(item)).await;return;
            };
            let mut members=Vec::new();
            let count:i64=profile.ships.iter().map(|ship|ship.count).sum();
            let mut ordinal=0;
            let mut failure=None;
            for ship in &profile.ships {
                let Some(ty)=world.sde().types.get(ship.type_id) else {failure=Some(infinity_service::call::db_err(anyhow::anyhow!("missing validated den patrol NPC")));break;};
                let Some(npc_radius)=ty.radius.filter(|radius|radius.is_finite()&&*radius>0.0) else {failure=Some(infinity_service::call::db_err(anyhow::anyhow!("missing validated den patrol radius")));break;};
                for _ in 0..ship.count {
                    let angle=std::f64::consts::TAU*ordinal as f64/count as f64;
                    let radius=f64::from(ball.radius)+npc_radius;
                    let position=[ball.pos[0]+radius*angle.cos(),ball.pos[1]+radius*angle.sin(),ball.pos[2]];
                    match crate::services::combat::npc::spawn_pending(world.db(),&world,system,ty,profile.corporation,position,infinity_core::time::now_ms()).await {
                        Ok(id)=>members.push(id),Err(error)=>{failure=Some(error);break;}
                    }
                    ordinal+=1;
                }
                if failure.is_some() {break;}
            }
            if let Some(error)=failure {
                tracing::warn!(?error,item,"mercenary den passive patrol preparation failed");
                world.with(system,move |s| {
                    for member in members {s.mercenary_dens.pending_guards.remove(&member);s.destroy_ball(member);}
                    s.mercenary_dens.responses.remove(&item);
                }).await;
                return;
            }
            let installed=world.with(system,move |s| {
                let admitted=s.ball_token_current(token)&&s.mercenary_den(item).is_some_and(|row|!row.patrol_triggered)
                    &&s.mercenary_dens.responses.get(&item).is_some_and(|response|!response.closed&&response.members.is_empty())
                    &&members.iter().all(|member|s.contains(*member)&&s.is_npc(*member));
                if !admitted {
                    for member in members {s.mercenary_dens.pending_guards.remove(&member);s.destroy_ball(member);}
                    if s.ball_token_current(token) {s.cancel_unproduced_den_patrol(item);}
                    return false;
                }
                s.spawn_group(members.iter().copied(),move |s| {
                    let members=if let Some(response)=s.mercenary_dens.responses.get_mut(&item) {response.closed=true;std::mem::take(&mut response.members)}else{Vec::new()};
                    for member in members {s.mercenary_dens.pending_guards.remove(&member);}
                });
                if let Some(response)=s.mercenary_dens.responses.get_mut(&item) {response.members=members;}
                true
            }).await.unwrap_or(false);
            if !installed {return;}
            let resources=crate::services::mercenary_dens::model::Resources{db:world.db().clone(),sde:world.sde().clone(),world:world.clone()};
            match crate::services::mercenary_dens::combat::patrol_ready(&resources,item).await {
                Ok(true)=>{world.with(system,move |s|s.activate_den_patrol(item,token)).await;},
                result=>{
                    if let Err(error)=result {tracing::warn!(?error,item,"mercenary den patrol admission failed");}
                    world.with(system,move |s| {s.clear_den_patrol(item);s.mercenary_dens.responses.remove(&item);}).await;
                }
            }
        });
    }
    fn activate_den_patrol(&mut self,item:i64,token:crate::space::system::observers::BallToken) {
        if !self.ball_token_current(token) {self.clear_den_patrol(item);return;}
        let Some(response)=self.mercenary_dens.responses.remove(&item) else {return;};
        if !response.closed {
            for &member in &response.members {
                self.mercenary_dens.pending_guards.remove(&member);
                for &attacker in &response.attackers {self.add_aggressor(member,attacker);}
            }
        }
        self.mercenary_dens.responses.insert(item,response);
    }
    pub(crate) fn hold_den_patrol_guard(&mut self,item:i64) {self.mercenary_dens.pending_guards.insert(item);}
    pub(crate) fn discard_den_patrol_guard(&mut self,item:i64) {self.mercenary_dens.pending_guards.remove(&item);}
    pub(super) fn cancel_unproduced_den_patrol(&mut self,item:i64) {
        if self.mercenary_den(item).is_some_and(|row|!row.patrol_triggered) {
            self.clear_den_patrol(item);self.mercenary_dens.responses.remove(&item);
        }
    }
    pub(super) fn clear_den_patrol(&mut self,item:i64) {
        let members=if let Some(response)=self.mercenary_dens.responses.get_mut(&item) {response.closed=true;std::mem::take(&mut response.members)}else{Vec::new()};
        for member in members {self.mercenary_dens.pending_guards.remove(&member);self.destroy_ball(member);}
    }
}
