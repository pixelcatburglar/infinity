//! Orbital skyhook and reagent-silo components from the startup component dataset.
//! Mirrors `spacecomponents/client/components/{orbitalSkyhook,linkWithShip}.py`.
//! These profiles contain static capabilities only; ownership, windows and links
//! remain durable gameplay state. No component is synthesized from type defaults.
use anyhow::{ensure, Context};
use serde_json::Value;
use super::{integer, number};

/// SDE published Orbital Skyhook type.
pub const TYPE_SKYHOOK: i32 = 81080;
/// SDE published Orbital Skyhook Reagent Silo type.
pub const TYPE_REAGENT_SILO: i32 = 81933;

#[derive(Clone, Debug)]
pub struct SkyhookDefinition {
    pub activate_seconds: i64,
    pub max_security: f64,
    pub global: bool,
    pub stargates_stations_m: f64,
    pub orbital_structures_m: f64,
    pub deploy_at_range_m: f64,
    pub own_group_m: f64,
    pub control_tower_m: f64,
    pub disallow_void: bool,
    pub disallow_abyss: bool,
    pub disallow_wormhole: bool,
    pub disallow_triglavian: bool,
    pub replaces_types: Vec<i32>,
    pub can_anchor: bool,
    pub can_unanchor: bool,
}
#[derive(Clone, Debug)]
pub struct SiloDefinition {
    pub ship_type_list: i64,
    pub omega_only: bool,
    pub range_m: f64,
    pub link_seconds: i64,
    pub dbuffs: Vec<(i32, f64)>,
    pub character_energy_cost: Option<f64>,
    pub interference_cost: Option<f64>,
    pub apply_pvp: bool,
}

pub(super) fn skyhook(ty: &crate::types::TypeData, data: &Value) -> anyhow::Result<SkyhookDefinition> {
    let orbital = data.get("orbitalSkyhook").context("missing orbitalSkyhook")?;
    let deploy = data.get("deploy").context("missing skyhook deploy")?;
    ensure!(deploy.get("fixedPlanetDistanceFunc").and_then(Value::as_str) == Some("skyhook")
        && flag(deploy, "launchForOwnCorp")? && flag(deploy, "isForPlayerOwnableSpace")?, "invalid skyhook deployment authority");
    for key in ["requiresFleet", "requiresAlliance", "disallowIfCynoBlocked", "disallowInWarpDisruptedDungeon", "flagAsSuspectWhenDeployed"] {
        ensure!(!flag(deploy, key)?, "unsupported skyhook deployment gate {key}");
    }
    let replaces_types = orbital.get("replacesTypeIDs").and_then(Value::as_array).context("missing replacement types")?
        .iter().map(|v| Ok(i32::try_from(v.as_i64().context("invalid replacement type")?)?)).collect::<anyhow::Result<Vec<_>>>()?;
    let row = SkyhookDefinition {
        activate_seconds: integer(data.get("activate").context("missing skyhook activate")?, "durationSeconds")?,
        max_security: number(deploy, "maxSecurityLevel")?,
        global: flag(data.get("physics").context("missing skyhook physics")?, "isAlwaysGlobal")?,
        stargates_stations_m: number(deploy, "minDistanceFromStargatesAndStations")?,
        orbital_structures_m: number(deploy, "minDistanceFromSovAndOrbitalStructures")?,
        deploy_at_range_m: number(deploy, "deployAtRange")?,
        own_group_m: number(deploy, "minDistanceFromOwnGroup")?,
        control_tower_m: number(deploy, "minDistanceFromControlTower")?,
        disallow_void: flag(deploy, "disallowInVoidSpace")?,
        disallow_abyss: flag(deploy, "disallowInAbyssSpace")?,
        disallow_wormhole: flag(deploy, "disallowInWormholeSpace")?,
        disallow_triglavian: flag(deploy, "disallowInTriglavianSpace")?,
        replaces_types,
        can_anchor: ty.effects().iter().any(|e| e.effect_id == infinity_core::consts::dogma::EFFECT_ANCHOR_DROP),
        can_unanchor: ty.effects().iter().any(|e| e.effect_id == infinity_core::consts::dogma::EFFECT_ANCHOR_LIFT),
    };
    ensure!(row.activate_seconds > 0 && row.max_security.is_finite()
        && [row.stargates_stations_m, row.orbital_structures_m, row.deploy_at_range_m, row.own_group_m, row.control_tower_m].iter().all(|v| v.is_finite() && *v >= 0.0), "invalid skyhook profile");
    Ok(row)
}
pub(super) fn silo(data: &Value) -> anyhow::Result<SiloDefinition> {
    ensure!(data.get("skyhookReagentSilo").is_some(), "missing silo component");
    let link = data.get("linkWithShip").context("missing silo linkWithShip")?;
    let optional = |key| match link.get(key) { None | Some(Value::Null) => Ok(None), Some(_) => number(link, key).map(Some) };
    let dbuffs = link.get("dbuffs").and_then(Value::as_object).context("missing link dbuffs")?.iter()
        .map(|(id, value)| Ok((id.parse::<i32>()?, value.as_f64().filter(|v| v.is_finite()).context("invalid link dbuff")?)))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let row = SiloDefinition { ship_type_list: integer(link, "linkableShipTypeListID")?, omega_only: flag(link, "omegaOnly")?,
        range_m: number(link, "maxLinkRange")?, link_seconds: integer(link, "linkDuration")?, dbuffs,
        character_energy_cost: optional("characterEnergyCost")?, interference_cost: optional("solarsystemInterferenceCost")?,
        apply_pvp: flag(link, "applyPvpFlag")? };
    ensure!(row.ship_type_list > 0 && row.range_m.is_finite() && row.range_m > 0.0 && row.link_seconds > 0
        && [row.character_energy_cost, row.interference_cost].iter().flatten().all(|v| v.is_finite() && *v >= 0.0), "invalid silo link profile");
    Ok(row)
}
fn flag(data: &Value, key: &str) -> anyhow::Result<bool> {
    let value = integer(data, key)?;
    ensure!(matches!(value, 0 | 1), "invalid skyhook flag {key}");
    Ok(value == 1)
}
