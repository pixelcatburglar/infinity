//! Transient automatic compression preferences for the module button in
//! `eve/client/script/ui/inflight/shipModuleButton/shipmodulebutton.py`.
//! The resident fit authenticates online fitted modules; live compressor tokens
//! and SDE type lists select eligible products. No database work runs here.
//! Preferences do not survive ship departure or restart.
use super::System;
use infinity_core::consts::dogma::EFFECT_INDUSTRIAL_ITEM_COMPRESSION;
use infinity_sde::Sde;
use super::Compressor;
use std::sync::Arc;
use marshal::Value;

impl System {
    /// Return the largest active compressor range supporting this type.
    pub(crate) fn compressor_range(&self, ship: i64, type_id: i32, sde: &infinity_sde::Sde) -> Option<f64> {
        let ty = sde.types.get(type_id)?;
        self.compressor_range_matching(ship, |list| sde.typelists.contains(list, type_id, ty.group_id, ty.category_id))
    }
    pub(in crate::space) fn compressor_range_matching(&self, ship: i64, matches: impl Fn(i64) -> bool) -> Option<f64> {
        self.ball(ship)?;
        self.compressors.get(&ship)?.values()
            .filter(|entry| !entry.generation.load(std::sync::atomic::Ordering::Acquire) && matches(entry.list))
            .map(|entry| entry.range)
            .reduce(f64::max)
    }
    /// Advertise the union of active compressor lists on the ship's slim item.
    pub(crate) fn set_compressor(&mut self, ship: i64, module: i64, generation: Arc<std::sync::atomic::AtomicBool>, list: i64, range: f64) {
        if self.ball(ship).is_none() || list <= 0 || !range.is_finite() || range <= 0.0 { return; }
        self.compressors.entry(ship).or_default().insert(module, Compressor { generation, list, range });
        self.publish_compressors(ship);
    }
    pub(crate) fn remove_compressor(&mut self, ship: i64, module: i64, generation: &Arc<std::sync::atomic::AtomicBool>) {
        let Some(modules) = self.compressors.get_mut(&ship) else { return };
        if !modules.get(&module).is_some_and(|entry| Arc::ptr_eq(&entry.generation, generation)) { return; }
        modules.remove(&module);
        if modules.is_empty() { self.compressors.remove(&ship); }
        self.publish_compressors(ship);
    }
    fn publish_compressors(&mut self, ship: i64) {
        let mut ranges = std::collections::BTreeMap::<i64, f64>::new();
        if let Some(modules) = self.compressors.get(&ship) {
            for entry in modules.values() {
                ranges.entry(entry.list).and_modify(|range| *range = range.max(entry.range)).or_insert(entry.range);
            }
        }
        let value = (!ranges.is_empty()).then(|| Value::Dict(
            ranges.into_iter().map(|(list, range)| (Value::Int(list), Value::Float(range))).collect()));
        self.publish_slim_field(ship, "compression_facility_typelists", value);
    }
    pub(crate) fn auto_compression_enabled(&self, ship: i64, module: i64) -> bool {
        self.auto_compression.contains(&(ship, module))
    }

    pub(crate) fn compressor_module_active(&self, ship: i64, module: i64) -> bool {
        self.compressors.get(&ship).and_then(|modules| modules.get(&module))
            .is_some_and(|entry| !entry.generation.load(std::sync::atomic::Ordering::Acquire))
    }
    pub(in crate::space) fn clear_auto_compression_module(&mut self, ship: i64, module: i64) {
        self.auto_compression.remove(&(ship, module));
    }

    pub(in crate::space) fn reconcile_auto_compression(&mut self, ship: i64) {
        let combat = &self.actor_combat;
        self.auto_compression.retain(|&(owner, module)| owner != ship
            || combat.get(&ship).is_some_and(|record|
                record.fit.dogma.module_state(module).is_some_and(|(online, _)| online)));
    }
    /// Authenticate an online fitted compressor without requiring activation.
    pub(crate) fn valid_auto_compression_module(&mut self, character: i64, ship: i64, module: i64) -> bool {
        if !self.pilot_ball(character).is_some_and(|ball| ball.id == ship) { return false; }
        self.with_combat_fit(ship, |fit, _, _| {
            fit.dogma.module_state(module).is_some_and(|(online, _)| online)
                && fit.dogma.fitted_modules().any(|(id, type_id)| id == module
                    && fit.dogma.sde().types.effects(type_id).iter().any(|effect| effect.effect_id == EFFECT_INDUSTRIAL_ITEM_COMPRESSION))
        }).unwrap_or(false)
    }

    /// Accept a preference before activation, but only for the pilot's online compressor.
    pub(crate) fn set_auto_compression(&mut self, character: i64, ship: i64, module: i64, enabled: bool) -> bool {
        if !self.valid_auto_compression_module(character, ship, module) { return false; }
        if enabled { self.auto_compression.insert((ship, module)); }
        else { self.auto_compression.remove(&(ship, module)); }
        true
    }

    pub(crate) fn compressor_module_supports(&self, ship: i64, module: i64, type_id: i32, sde: &Sde) -> bool {
        let Some(ty) = sde.types.get(type_id) else { return false };
        self.compressors.get(&ship).and_then(|modules| modules.get(&module)).is_some_and(|entry|
            !entry.generation.load(std::sync::atomic::Ordering::Acquire)
                && sde.typelists.contains(entry.list, type_id, ty.group_id, ty.category_id))
    }

    /// Only a running, opted-in compressor supporting the original resource qualifies.
    pub(crate) fn auto_compresses(&self, ship: i64, type_id: i32, sde: &Sde) -> bool {
        let Some(ty) = sde.types.get(type_id) else { return false };
        self.ball(ship).is_some() && sde.compression.get(type_id).is_some()
            && self.compressors.get(&ship).is_some_and(|modules| modules.iter().any(|(module, entry)| {
                self.auto_compression_enabled(ship, *module)
                    && !entry.generation.load(std::sync::atomic::Ordering::Acquire)
                    && sde.typelists.contains(entry.list, type_id, ty.group_id, ty.category_id)
            }))
    }
}
