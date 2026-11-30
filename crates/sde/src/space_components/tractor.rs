//! Typed automatic tractor components, loaded once from spacecomponentsbytype.
//! Client spacecomponents reads activation and cargoBay; dogma supplies towing
//! velocity and capacity. No per-cycle static reads or automatic salvage.
use super::*;
use infinity_core::consts::dogma::ATTR_MAX_TRACTOR_VELOCITY;

/// SDE inventory group Mobile Tractor Unit.
pub(super) const GROUP_MOBILE_TRACTOR_UNIT: i32 = 1250;

#[derive(Clone, Debug)]
pub struct TractorDefinition {
    pub deploy: super::DepotDefinition,
    pub max_range_m: f64,
    pub min_range_m: f64,
    pub cycle_seconds: i64,
    pub velocity_m_s: f64,
    pub cargo_capacity_m3: f64,
}

pub(super) fn definition(ty: &crate::types::TypeData, data: &Value) -> anyhow::Result<TractorDefinition> {
    let capacity = ty.fit_attribute(ATTR_CAPACITY).context("missing tractor capacity")?;
    let deploy = super::deployment_definition(ty.type_id, ty.category_id, Some(capacity), data, false)?;
    let beam = data.get("autoTractorBeam").context("missing autoTractorBeam")?;
    let max_range_m = number(beam, "maxRange")?;
    let min_range_m = number(beam, "minRange")?;
    let cycle_seconds = integer(beam, "cycleTimeSeconds")?;
    let velocity_m_s = ty.attribute(ATTR_MAX_TRACTOR_VELOCITY).context("missing tractor velocity")?;
    ensure!(max_range_m.is_finite() && min_range_m.is_finite() && max_range_m > min_range_m && min_range_m >= 0.0
        && cycle_seconds > 0 && velocity_m_s.is_finite() && velocity_m_s > 0.0, "invalid tractor component");
    ensure!(integer(data.get("autoLooter").context("missing autoLooter")?, "cycleTimeSeconds")? == cycle_seconds,
        "tractor and looter cycles differ");
    Ok(TractorDefinition { deploy, max_range_m, min_range_m, cycle_seconds, velocity_m_s, cargo_capacity_m3: capacity })
}
