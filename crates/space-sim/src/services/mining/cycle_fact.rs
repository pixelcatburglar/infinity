//! Capacity admission for one actual laser or drone delivery. The existing
//! actor checkpoint owns counts; transaction rollback or abandoned work releases
//! its reservation without a count. No persistent state or timer lives here.
use std::sync::{Arc, Weak};
use crate::space::World;
use infinity_service::call::CallError;

pub(crate) struct MiningCycleFact {
    world: Weak<World>, system: i64, character: i64, ship: i64, source: i64,
    finished: bool,
}
impl MiningCycleFact {
    pub(crate) async fn reserve(world: &Arc<World>, system: i64, character: i64, ship: i64, source: i64) -> Result<Self, CallError> {
        let weak = Arc::downgrade(world);
        world.with(system, move |actor| {
            actor.reserve_mining_fact(character, ship, source)?;
            Ok::<_, crate::space::combat_facts::Refusal>(Self { world: weak, system, character, ship, source, finished: false })
        }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("mining actor unavailable")))?
            .map_err(|error| CallError::Internal(anyhow::anyhow!("mining progress admission: {error:?}")))
    }
    pub(crate) fn finish(mut self, successful: bool) {
        self.publish(successful);
        self.finished = true;
    }
    fn publish(&self, successful: bool) {
        if let Some(world) = self.world.upgrade() {
            let (character, ship, source) = (self.character, self.ship, self.source);
            let at = infinity_core::time::filetime_now();
            world.post(self.system, move |actor| actor.record_mining_fact(character, ship, source, false, successful, at));
        }
    }
}
impl Drop for MiningCycleFact {
    fn drop(&mut self) {
        if !self.finished { self.publish(false); }
    }
}
