//! Startup profiles for micro-jump units, scan inhibitors and observatories.
//! Mirrors the client space-component deploy/activate/decay contracts. Runtime
//! behaviour shares the ordinary persistent deployable lifecycle, not a new table.
use anyhow::{ensure, Context};
use infinity_core::consts::{deployables::{GROUP_MOBILE_MICRO_JUMP_UNIT, GROUP_MOBILE_SCAN_INHIBITOR, GROUP_MOBILE_OBSERVATORIES}, CATEGORY_DEPLOYABLE};
use serde_json::Value;
use super::{cyno::{self, CynoDefinition}, integer, number};

#[derive(Clone, Copy, Debug)]
pub enum Behaviour {
    MicroJump { interaction_range_m: f64, spool_ms: i64, max_ship_mass: f64 },
    ScanBlocker { range_m: f64 },
    Observatory { interval_seconds: i64, decloak_probability: f64 },
}

#[derive(Clone, Debug)]
pub struct RemainingDefinition {
    pub deploy: CynoDefinition,
    pub behaviour: Behaviour,
    pub wormhole_m: f64,
    pub max_per_system: Option<i64>,
    pub suspect_when_deployed: bool,
    pub always_global: bool,
}

pub(super) fn supported_group(group: Option<i32>) -> bool {
    matches!(group, Some(GROUP_MOBILE_MICRO_JUMP_UNIT | GROUP_MOBILE_SCAN_INHIBITOR | GROUP_MOBILE_OBSERVATORIES))
}

pub(super) fn definition(ty: &crate::types::TypeData, data: &Value) -> anyhow::Result<RemainingDefinition> {
    ensure!(supported_group(ty.group_id) && ty.category_id == Some(CATEGORY_DEPLOYABLE)
        && ty.published == Some(true), "unsupported remaining deployable");
    // All published types in these groups have no scoop component. Do not
    // grant retrieval merely because their roots share a lifecycle with depots.
    ensure!(data.get("scoop").is_none(), "unexpected remaining deployable scoop");
    let deploy = data.get("deploy").context("missing deploy")?;
    let behaviour = match ty.group_id {
        Some(GROUP_MOBILE_MICRO_JUMP_UNIT) => {
            let row = data.get("microJumpDriver").context("missing microJumpDriver")?;
            let interaction_range_m = number(row, "interactionRange")?;
            let spool_ms = integer(row, "spoolUpDurationMillisec")?;
            let max_ship_mass = number(row, "maxShipMass")?;
            ensure!(interaction_range_m.is_finite() && interaction_range_m > 0.0
                && spool_ms > 0 && max_ship_mass.is_finite() && max_ship_mass > 0.0, "invalid microJumpDriver");
            Behaviour::MicroJump { interaction_range_m, spool_ms, max_ship_mass }
        }
        Some(GROUP_MOBILE_SCAN_INHIBITOR) => {
            // The static key is camel-case even though the client module filename is lower-case.
            let row = data.get("scanBlocker").context("missing scanBlocker")?;
            let range_m = number(row, "range")?;
            ensure!(range_m.is_finite() && range_m > 0.0 && !cyno::flag(row, "blocksSelf")?
                && !cyno::flag(row, "systemWideBlock")?, "invalid mobile scanBlocker");
            Behaviour::ScanBlocker { range_m }
        }
        Some(GROUP_MOBILE_OBSERVATORIES) => {
            let row = data.get("decloakEmitter").context("missing decloakEmitter")?;
            let interval_seconds = integer(row, "interval")?;
            let decloak_probability = number(row, "decloakProbability")?;
            ensure!(interval_seconds > 0 && decloak_probability.is_finite()
                && (0.0..=1.0).contains(&decloak_probability), "invalid decloakEmitter");
            Behaviour::Observatory { interval_seconds, decloak_probability }
        }
        _ => anyhow::bail!("unsupported remaining deployable group"),
    };
    let wormhole_m = deploy.get("minDistanceFromWormhole").map(|_| number(deploy, "minDistanceFromWormhole")).transpose()?.unwrap_or(0.0);
    let max_per_system = deploy.get("maxPerSolarSystem").map(|_| integer(deploy, "maxPerSolarSystem")).transpose()?;
    ensure!(wormhole_m.is_finite() && wormhole_m >= 0.0 && max_per_system.is_none_or(|count| count > 0), "invalid deployment limits");
    let always_global = data.get("physics").map(|row| cyno::flag(row, "isAlwaysGlobal")).transpose()?.unwrap_or(false);
    Ok(RemainingDefinition { deploy: cyno::deployment(data)?, behaviour, wormhole_m, max_per_system,
        suspect_when_deployed: cyno::flag(deploy, "flagAsSuspectWhenDeployed")?, always_global })
}

#[cfg(test)]
mod tests;
