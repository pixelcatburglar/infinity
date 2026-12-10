//! Published mobile cynosural beacon and inhibitor components, read once at startup.
//! Mirrors the client deploy, activate, decay and cynosural components.
//! No runtime fleet or suppression state is stored in this immutable profile.
use anyhow::{ensure, Context};
use serde_json::Value;
use super::{integer, number};

/// SDE inventory group Mobile Cynosural Beacon.
pub const GROUP_MOBILE_CYNOSURAL_BEACON: i32 = 4093;
/// SDE published mobile cynosural beacon types; the high-security prototype is unpublished.
pub const TYPE_MOBILE_CYNOSURAL_BEACON: i32 = 57319;
pub const TYPE_COVERT_MOBILE_CYNOSURAL_BEACON: i32 = 59630;
/// SDE Mobile Cynosural Inhibitor group and published type.
pub const GROUP_MOBILE_CYNOSURAL_INHIBITOR: i32 = 1249;
pub const TYPE_MOBILE_CYNOSURAL_INHIBITOR: i32 = 33476;

#[derive(Clone, Debug)]
pub struct CynoDefinition {
    pub deploy_range_m: f64,
    pub own_group_m: f64,
    pub control_tower_m: f64,
    pub ess_m: f64,
    pub stargate_m: f64,
    pub station_m: f64,
    pub inhibition_range_m: Option<f64>,
    pub max_security: f64,
    pub activate_seconds: i64,
    pub decay_seconds: i64,
    pub requires_fleet: bool,
    pub disallow_if_cyno_blocked: bool,
    pub disallow_in_warp_disrupted_dungeon: bool,
    pub disallow_in_abyss: bool,
    pub disallow_in_wormhole: bool,
    pub disallow_in_triglavian: bool,
}

pub(super) fn definition(ty: &crate::types::TypeData, data: &Value) -> anyhow::Result<CynoDefinition> {
    let inhibitor = ty.type_id == TYPE_MOBILE_CYNOSURAL_INHIBITOR;
    ensure!((matches!(ty.type_id, TYPE_MOBILE_CYNOSURAL_BEACON | TYPE_COVERT_MOBILE_CYNOSURAL_BEACON)
        && ty.group_id == Some(GROUP_MOBILE_CYNOSURAL_BEACON)
        || inhibitor && ty.group_id == Some(GROUP_MOBILE_CYNOSURAL_INHIBITOR))
        && ty.published == Some(true)
        && ty.category_id == Some(infinity_core::consts::CATEGORY_DEPLOYABLE), "unsupported mobile cynosural type");
    ensure!(data.get(if inhibitor { "cynoInhibitor" } else { "cynoBeaconGenerator" }).is_some()
        && data.get("scoop").is_none(), "mobile cynosural components");
    ensure!(!flag(data.get("deploy").context("missing deploy")?, "flagAsSuspectWhenDeployed")?, "unexpected suspect beacon");
    let mut row = deployment(data)?;
    row.inhibition_range_m = if inhibitor { Some(number(data.get("cynoInhibitor").context("missing cynoInhibitor")?, "range")?) } else { None };
    ensure!(row.inhibition_range_m.is_none_or(|range| range.is_finite() && range > 0.0), "invalid inhibition range");
    Ok(row)
}

/// Shared deploy/activate/decay profile; feature consumers enforce its real gates.
pub(super) fn deployment(data: &Value) -> anyhow::Result<CynoDefinition> {
    let deploy = data.get("deploy").context("missing deploy")?;
    for key in ["launchForOwnCorp", "requiresAlliance", "disallowInVoidSpace", "isForPlayerOwnableSpace"] {
        ensure!(!flag(deploy, key)?, "unsupported beacon deployment gate {key}");
    }
    let decay = data.get("decay").context("missing decay")?;
    ensure!(flag(decay, "enableInteractionExtensions")?, "missing decay interaction extension capability");
    ensure!(flag(data.get("dogmatic").context("missing dogmatic")?, "isPersisted")?, "beacon must persist");
    let row = CynoDefinition {
        deploy_range_m: number(deploy, "deployAtRange")?,
        own_group_m: number(deploy, "minDistanceFromOwnGroup")?,
        control_tower_m: number(deploy, "minDistanceFromControlTower")?,
        ess_m: deploy.get("minDistanceFromESS").map(|_| number(deploy, "minDistanceFromESS")).transpose()?.unwrap_or(0.0),
        stargate_m: deploy.get("minDistanceFromStargatesAndStations").map(|_| number(deploy, "minDistanceFromStargatesAndStations")).transpose()?.unwrap_or(0.0),
        station_m: deploy.get("minDistanceFromStargatesAndStations").map(|_| number(deploy, "minDistanceFromStargatesAndStations")).transpose()?.unwrap_or(0.0),
        inhibition_range_m: None,
        max_security: number(deploy, "maxSecurityLevel")?,
        activate_seconds: integer(data.get("activate").context("missing activate")?, "durationSeconds")?,
        decay_seconds: integer(decay, "durationSeconds")?,
        requires_fleet: flag(deploy, "requiresFleet")?,
        disallow_if_cyno_blocked: flag(deploy, "disallowIfCynoBlocked")?,
        disallow_in_warp_disrupted_dungeon: flag(deploy, "disallowInWarpDisruptedDungeon")?,
        disallow_in_abyss: flag(deploy, "disallowInAbyssSpace")?,
        disallow_in_wormhole: flag(deploy, "disallowInWormholeSpace")?,
        disallow_in_triglavian: flag(deploy, "disallowInTriglavianSpace")?,
    };
    ensure!(row.deploy_range_m > 0.0 && row.activate_seconds > 0 && row.decay_seconds > row.activate_seconds
        && [row.deploy_range_m, row.own_group_m, row.control_tower_m, row.ess_m, row.stargate_m, row.station_m].iter().all(|v| v.is_finite() && *v >= 0.0)
        && row.inhibition_range_m.is_none_or(|range| range.is_finite() && range > 0.0)
        && row.max_security.is_finite() && (-1.0..=1.0).contains(&row.max_security), "invalid beacon components");
    Ok(row)
}

pub(super) fn flag(value: &Value, key: &str) -> anyhow::Result<bool> {
    let value = integer(value, key)?;
    ensure!(matches!(value, 0 | 1), "invalid component flag {key}");
    Ok(value == 1)
}
