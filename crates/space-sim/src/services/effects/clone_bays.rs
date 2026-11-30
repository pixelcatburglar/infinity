//! Ship clone bay facility publication for one accepted activation.
//!
//! Effect 2858 (Clone Vat Bay) and effect 8093 (Tactical Capsuleer Recloner)
//! stay modifier effects. Their speed, warp and cloak restrictions come from
//! the SDE modifier rows on the resident fit. This module publishes and retires
//! the actor facility for the activation the lifecycle has actually accepted.
//! Resident fit changes are applied by the space publication seam from the fit
//! it already holds. The recloner facility's own fuel facts are read from the
//! same resident fit; the arrival protection policy lives in
//! `space::recloner::protection`, not here.
use crate::services::effects::lifecycle::Cycle;
use crate::space::{clone_bays, recloner, System};

/// Publish the facility for an activation the lifecycle accepted.
pub(super) fn publish_accepted(system: &mut System, cycle: &Cycle) {
    let Some(module) = cycle.modules.first() else { return };
    let Some((vat, bay)) = system.with_combat_fit(cycle.cx.ship_id, |fit, _, _| (
        clone_bays::facility_facts(&fit.dogma, module.id),
        recloner::facility_facts(&fit.dogma, module.id),
    )) else { return };
    if let Some(facts) = vat { system.publish_clone_vat(cycle.cx.ship_id, module.id, cycle.stop.clone(), facts); }
    if let Some(facts) = bay { system.publish_recloner(cycle.cx.ship_id, module.id, cycle.stop.clone(), facts); }
}

/// Retire only the facility whose activation pointer matches this cycle.
pub(super) fn retire_activation(system: &mut System, cycle: &Cycle) {
    let Some(module) = cycle.modules.first() else { return };
    system.retire_clone_vat_generation(cycle.cx.ship_id, module.id, &cycle.stop);
    system.retire_recloner_generation(cycle.cx.ship_id, module.id, &cycle.stop);
}

#[cfg(all(test, feature = "tests-effects"))]
#[path = "clone_bays/tests.rs"]
mod tests;
