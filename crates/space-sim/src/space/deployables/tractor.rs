//! Automatic tractor state inside the existing deployment record. Activation
//! uses the shared phase deadline; towing uses queued FOLLOW/restore actions.
//! Only a genuine arrived-item transfer leaves the actor. No scans perform SQL,
//! Lua calls, fit evaluation or scene-inventory cloning. No automatic salvage.
use super::{DepotProfile, System};
use crate::services::{ship::deployables::{PHASE_ACTIVE, PHASE_DEPLOYING}}; use infinity_service::call::CallError;
use infinity_sde::space_components::tractor::TractorDefinition;
use crate::lua::content::fields_deployables::tractor::TargetFamily;
use crate::space::system::observers::BallToken;
use std::{collections::HashSet, sync::{Arc, atomic::{AtomicBool, Ordering}}};
#[path = "tractor/selection.rs"]
pub(crate) mod selection;
use crate::services::effects::projection::ProjectionSource;
use crate::space::system::presentation::{ModuleFx, FxRetention};
use crate::space::FxModule;
/// Client effect GUID for a tractor-beam presentation.
const TRACTOR_GUID: &str = "effects.TractorBeam";

pub(crate) struct Pull {
    pub target: i64,
    pub token: BallToken,
    pub stop: Arc<AtomicBool>,
}
pub(crate) struct AutomaticTractor {
    pub definition: TractorDefinition,
    pub family: TargetFamily,
    pub pull: Option<Pull>,
    pub in_flight: bool,
    pub completed: HashSet<BallToken>,
}
impl AutomaticTractor {
    pub(crate) fn access_profile(&self) -> DepotProfile { DepotProfile::of(&self.definition.deploy) }
}

impl System {
    pub(crate) fn install_automatic_tractor(&mut self, item: i64) -> Result<(), CallError> {
        let refused = || infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION);
        let row = self.deployable(item).ok_or_else(refused)?;
        let pin = crate::lua::retained_content(&row.policy_namespace, &row.policy_version)?;
        let type_id = self.ball(item).ok_or_else(refused)?.type_id;
        let family = pin.fields_deployables().and_then(|policy| policy.tractor(type_id)).ok_or_else(refused)?;
        let definition = self.sde().and_then(|sde| sde.space_components.tractor(type_id)).cloned().ok_or_else(refused)?;
        let deployment = row.deployment_id;
        self.deployables.by_item.get_mut(&item).ok_or_else(refused)?.tractor = Some(AutomaticTractor {
            definition, family, pull: None, in_flight: false, completed: HashSet::new(),
        });
        let lifecycle = self.deployable(item).ok_or_else(refused)?.current;
        self.publish_depot_component(item, &lifecycle);
        self.arm_depot_deadline(item, deployment);
        self.arm_automatic_tractor(item, deployment);
        Ok(())
    }

    pub(crate) fn stop_automatic_tractor(&mut self, item: i64) {
        let pull = self.deployables.by_item.get_mut(&item).and_then(|row| row.tractor.as_mut()).and_then(|tractor| tractor.pull.take());
        if let Some(pull) = pull {
            pull.stop.store(true, Ordering::Relaxed);
            self.retire_fx_activation(ProjectionSource::Module(item), &pull.stop);
            self.end_tractor(pull.target, item, &pull.stop);
        }
    }

    fn arm_automatic_tractor(&mut self, item: i64, deployment: i64) {
        let Some(row) = self.deployable(item) else { return };
        let Some(tractor) = &row.tractor else { return };
        if row.deployment_id != deployment { return; }
        let delay = infinity_core::time::seconds_to_ms(tractor.definition.cycle_seconds as f64) as i64;
        self.schedule_at_named(self.ms + delay, "automatic tractor", move |system| {
            if system.deployable(item).is_none_or(|row| row.deployment_id != deployment) { return; }
            system.automatic_tractor_cycle(item, deployment);
            system.arm_automatic_tractor(item, deployment);
        });
    }

    fn automatic_tractor_cycle(&mut self, item: i64, deployment: i64) {
        let now = infinity_core::time::filetime_now();
        let Some(row) = self.deployable(item) else { return };
        if row.lifecycle_owned() || row.current.expires_at <= now
            || !matches!(self.combat_phase(item), Some(crate::space::combat::CombatPhase::Live)) {
            self.stop_automatic_tractor(item); return;
        }
        if row.current.phase == PHASE_DEPLOYING { self.fold_due(item, deployment, row.current.revision); }
        let Some(row) = self.deployable(item) else { return };
        if row.current.phase != PHASE_ACTIVE { return; }
        let Some(tractor) = &row.tractor else { return };
        if tractor.in_flight { return; }
        if let Some(pull) = &tractor.pull {
            let (target, token) = (pull.target, pull.token);
            if !self.ball_token_current(token) || !self.tractor_bound(target, item, &pull.stop) || !self.automatic_tractor_entitled(item, target)
                || self.automatic_tractor_gap(item, target).is_none_or(|gap| gap > tractor.definition.max_range_m) {
                self.stop_automatic_tractor(item); return;
            }
            if self.automatic_tractor_gap(item, target).is_none_or(|gap| gap > tractor.definition.deploy.access_range_m) { return; }
            let Some(world) = self.combat_world() else { return };
            let Some(row) = self.deployables.by_item.get_mut(&item) else { return };
            let Some(tractor) = &mut row.tractor else { return };
            tractor.in_flight = true;
            let system = self.id;
            let work_world = world.clone();
            let completion = crate::services::ship::deployables::tractor::Completion::new(world, system, item, deployment, token);
            // Rejection drops the same completion guard as worker cancellation.
            let _ = self.try_defer(async move {
                let result = crate::services::ship::deployables::tractor::collect(&work_world, system, item, deployment, target, token).await;
                if let Err(error) = &result { tracing::warn!(target: "infinity_server::space::system::deployables::tractor", item, target, ?error, "automatic tractor transfer refused"); }
                completion.finish(result.ok());
            });
            return;
        }
        let Some((target, token)) = self.select_automatic_tractor_target(item) else { return };
        let Some(tractor) = self.deployable(item).and_then(|row| row.tractor.as_ref()) else { return };
        let (velocity, stop_range) = (tractor.definition.velocity_m_s as f32, tractor.definition.min_range_m as f32);
        let stop = Arc::new(AtomicBool::new(false));
        if self.begin_tractor(target, item, stop.clone(), velocity, stop_range, item) {
            self.begin_fx_activation(ProjectionSource::Module(item), item, Some(target), stop.clone());
            let type_id = self.ball(item).map(|ball| ball.type_id).unwrap_or_default();
            let duration_ms = self.deployable(item).map(|row| infinity_core::time::unix_ms_from_filetime_ceil(row.current.expires_at) - self.ms).unwrap_or(1) as f64;
            self.publish_module_fx(ProjectionSource::Module(item), &stop, ModuleFx {
                module: FxModule::Item { item: Some(item), type_id }, guid: TRACTOR_GUID.into(), charge: None, offensive: false,
                duration_ms, repeat: 0, graphic_info: marshal::Value::None,
            }, true, FxRetention::Current);
            if let Some(tractor) = self.deployables.by_item.get_mut(&item).and_then(|row| row.tractor.as_mut()) {
                tractor.pull = Some(Pull { target, token, stop });
            }
        }
    }

    pub(crate) fn finish_automatic_tractor(&mut self, item: i64, deployment: i64, target: BallToken, outcome: Option<bool>) {
        let empty = self.ball_token_current(target) && self.ball(target.id()).is_some_and(|ball|
            ball.slim.iter().any(|(key, value)| *key == "isEmpty" && *value == marshal::Value::Bool(true)));
        if let Some(row) = self.deployables.by_item.get_mut(&item).filter(|row| row.deployment_id == deployment) {
            if let Some(tractor) = &mut row.tractor {
                tractor.in_flight = false;
                if outcome.is_some_and(|blocked| blocked || empty) { tractor.completed.insert(target); }
            }
            self.stop_automatic_tractor(item);
        }
    }
    pub(crate) fn automatic_tractor_cargo_changed(&mut self, item: i64, deployment: i64) {
        if let Some(tractor) = self.deployables.by_item.get_mut(&item).filter(|row| row.deployment_id == deployment).and_then(|row| row.tractor.as_mut()) {
            tractor.completed.clear();
        }
    }
    /// A real root-content publication invalidates only that target, across
    /// the existing deployment records; never a timer or inventory query.
    pub(crate) fn automatic_tractor_source_changed(&mut self, root: i64) {
        let Some(token) = self.ball_token(root) else { return };
        for row in self.deployables.by_item.values_mut() {
            if let Some(tractor) = &mut row.tractor { tractor.completed.remove(&token); }
        }
    }
}

#[cfg(all(test, feature = "tests-ships"))]
#[path = "tractor/tests.rs"]
mod tests;
