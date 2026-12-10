//! One-off structure inventory admission held through the existing transaction.
//! One actor reservation blocks movement and scene exit for both orbital
//! extraction and Hub inventory operations until the owning RAII guard releases.
//! Durable authority and loaded holds remain their existing owners.
use std::sync::{Arc,Weak};
use infinity_service::call::CallError;
use crate::space::{World,System,MODE_WARP,combat::CombatPhase};

#[derive(Clone, Copy)]
pub(crate) enum Target { Skyhook(i64), Hub(i64), MercenaryDen(i64) }
impl Target {
    fn id(self) -> i64 { match self { Self::Skyhook(id) | Self::Hub(id) | Self::MercenaryDen(id) => id } }
    fn present(self, system: &System) -> bool {
        match self {
            Self::Skyhook(id) => system.skyhook_row(id).is_some_and(|row| row.item_id == id && row.state != "destroyed"),
            Self::Hub(id) => system.sovereignty.hub == Some(id),
            Self::MercenaryDen(id) => system.mercenary_den(id).is_some(),
        }
    }
    fn refused(self) -> CallError {
        match self {
            Self::Skyhook(_) => crate::services::skyhooks::authority::refused(),
            Self::Hub(_) => infinity_service::call::notify_error(infinity_core::messages::INSUFFICIENT_ROLE_FOR_OPERATION),
            Self::MercenaryDen(_) => crate::services::mercenary_dens::authority::refused(),
        }
    }
}

pub(crate) struct AccessGuard {world:Weak<World>,system:i64,ship:i64,token:u64}
impl Drop for AccessGuard {
    fn drop(&mut self) {
        if let Some(world)=self.world.upgrade() {
            let (ship,token)=(self.ship,self.token);
            world.post(self.system,move |s| {
                if s.structure_access.get(&ship)==Some(&token) {s.structure_access.remove(&ship);}
            });
        }
    }
}
impl World {
    pub(crate) async fn reserve_structure_access(self:&Arc<Self>,system:i64,target:Target,character:i64,ship:i64,range:f64)->Result<AccessGuard,CallError> {
        let token=crate::space::targeting::next_generation();
        let admitted=self.with(system,move |s| {
            if s.structure_access.contains_key(&ship)||!target.present(s) {return false;}
            let Some((source,target))=s.sampled_ball(ship).zip(s.sampled_ball(target.id())) else {return false;};
            let gap=crate::space::dist(source.pos,target.pos)-f64::from(source.radius)-f64::from(target.radius);
            if s.pilot_ball(character).is_none_or(|b|b.id!=ship)||source.char_id!=Some(character)||source.cloak!=0||source.mode==MODE_WARP
                ||s.combat_phase(ship)!=Some(CombatPhase::Live)||!gap.is_finite()||gap.max(0.0)>range {return false;}
            s.structure_access.insert(ship,token);true
        }).await.unwrap_or(false);
        if !admitted {return Err(target.refused());}
        Ok(AccessGuard{world:Arc::downgrade(self),system,ship,token})
    }
}
impl System {
    pub(crate) fn structure_access_held(&self,ship:i64)->bool {self.structure_access.contains_key(&ship)}
}
