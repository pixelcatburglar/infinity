//! Post-commit natural mining-cloud pulses from asteroid dogma data.
//! Mirrors dogma/const.py damageCloudChance/type and the SDE character-domain
//! suppression effects through the resident evaluator. Cloud handling adds no
//! database reads or immediate actor-state persistence per cycle. Damage,
//! combat facts and ship loss use the shared area pipeline. Cloud delay/duration
//! do not create lingering entities or repeated pulses: each delivery samples once.
use std::sync::{Arc, Weak};
use crate::{db::Db, space::{World, System}};
use infinity_core::{consts::dogma::mining::{ATTR_DAMAGE_CLOUD_CHANCE, ATTR_DAMAGE_CLOUD_TYPE}, vector::V3};
use infinity_dogma::Key;
use infinity_service::call::CallError;
use crate::space::combat_facts::CombatSource;

/// A reserved natural source survives committed depletion, but not a rollback
/// or abandoned extraction. Its existing combat-facts lifecycle owns capacity.
pub(super) struct Cloud {
    world: Weak<World>, system: i64, source: CombatSource, generation: u64, armed: bool,
    center: V3, chance: f64, cloud_type: i32, radius: f64, raw: [f64; 4],
}

impl Cloud {
    pub(super) async fn prepare(world: &Arc<World>, system: i64, ship: i64, character: i64,
        rock: i64, type_id: i32) -> Result<Option<Self>, CallError> {
        let sde = world.sde().clone();
        let Some(asteroid) = sde.types.get(type_id) else { return Ok(None) };
        let Some(base) = asteroid.attribute(ATTR_DAMAGE_CLOUD_CHANCE).filter(|chance| *chance > 0.0) else { return Ok(None) };
        let Some(cloud_type) = asteroid.attribute(ATTR_DAMAGE_CLOUD_TYPE) else { return Ok(None) };
        if !cloud_type.is_finite() || cloud_type <= 0.0 || cloud_type.fract() != 0.0 || cloud_type > f64::from(i32::MAX) {
            return Err(CallError::Internal(anyhow::anyhow!("invalid mining cloud type")));
        }
        let cloud_type = cloud_type as i32;
        let cloud = sde.types.get(cloud_type).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing mining cloud type {cloud_type}")))?;
        let radius = cloud.radius.filter(|radius| radius.is_finite() && *radius > 0.0)
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing mining cloud radius {cloud_type}")))?;
        let raw = crate::services::combat::ATTR_DAMAGE.map(|attr| cloud.attribute(attr).unwrap_or(0.0));
        if raw.iter().any(|value| !value.is_finite() || *value < 0.0) || !raw.iter().any(|value| *value > 0.0) {
            return Err(CallError::Internal(anyhow::anyhow!("invalid mining cloud damage {cloud_type}")));
        }
        let weak = Arc::downgrade(world);
        world.with(system, move |s| {
            if !s.ball(ship).is_some_and(|ball| ball.char_id == Some(character)) { return Ok(None); }
            let Some(center) = s.sample_position(rock) else { return Ok(None) };
            let Some(chance) = s.with_combat_fit(ship, |fit, _, _|
                fit.dogma.value_with_base(Key::Char, ATTR_DAMAGE_CLOUD_CHANCE, base)) else {
                return Err(CallError::Internal(anyhow::anyhow!("mining cloud resident fit unavailable")));
            };
            if !chance.is_finite() { return Err(CallError::Internal(anyhow::anyhow!("invalid fitted mining cloud probability"))); }
            if chance <= 0.0 { return Ok(None); }
            let (source, generation) = s.prepare_mining_cloud_source(rock, type_id)
                .map_err(|error| CallError::Internal(anyhow::anyhow!("mining cloud admission: {error:?}")))?;
            Ok(Some(Self { world: weak, system, source, generation, armed: true, center, chance: chance.min(1.0), cloud_type, radius, raw }))
        }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("mining actor unavailable")))?
    }

    fn apply_in_actor(&self, s: &mut System, db: &Db, sde: &infinity_sde::Sde, draw: impl FnOnce() -> f64)
        -> Option<crate::services::combat::damage::area::AreaCompletion> {
        if draw() >= self.chance { return None; }
        let mut victims = crate::services::effects::aoe::victims(s, self.source.entity.item_id, self.center, self.radius);
        Some(crate::services::combat::damage::area::apply_area_damage_in_actor(s, db, self.system,
            self.cloud_type, &mut victims, crate::services::effects::aoe::DamageApplication::Fixed(self.raw), self.source, sde, true))
    }

    pub(super) async fn start(mut self, db: &Db, world: &Arc<World>, draw: fn() -> f64)
        -> Result<Option<crate::services::combat::damage::area::AreaCompletion>, CallError> {
        // The actor closure holds only the pulse; lifecycle cleanup stays on
        // the worker, including when the actor refuses or the reply is lost.
        let pulse = Self { world: Weak::new(), system: self.system, source: self.source, generation: self.generation, armed: false,
            center: self.center, chance: self.chance, cloud_type: self.cloud_type, radius: self.radius, raw: self.raw };
        let db = db.clone();
        let sde = world.sde().clone();
        let completion = world.with(self.system, move |s| pulse.apply_in_actor(s, &db, &sde, draw)).await
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("mining cloud actor unavailable")))?;
        if completion.as_ref().is_some_and(|completion| completion.attempt_finished) { self.armed = false; }
        Ok(completion)
    }
}

/// Await only outside extraction's economy lock, after source admission and
/// damage have completed in the actor.
pub(super) async fn complete(completion: Option<crate::services::combat::damage::area::AreaCompletion>) -> Result<(), CallError> {
    let Some(completion) = completion else { return Ok(()) };
    let mut error = completion.fatal.or(completion.first_error);
    for receipt in completion.receipts {
        let result = receipt.await.map_err(|_| CallError::Internal(anyhow::anyhow!("mining cloud loss worker stopped"))).and_then(|result| result);
        if let Err(cause) = result { if error.is_none() { error = Some(cause); } }
    }
    match error { Some(error) => Err(error), None => Ok(()) }
}

impl Drop for Cloud {
    fn drop(&mut self) {
        if let Some(world) = self.world.upgrade() {
            let (source, generation, armed) = (self.source, self.generation, self.armed);
            world.post(self.system, move |s| {
                if armed { s.finish_combat_attempt(&source); }
                let _ = s.retire_combat_source(generation);
            });
        }
    }
}

#[cfg(all(test, feature = "tests-economy", feature = "tests-combat"))]
mod tests;
