//! Mobile deployable, skyhook and mercenary-den components from `sde_native.spacecomponentsbytype`.
//! Client readers include `spacecomponents/common/helper.py`; the decay component
//! enables interaction extensions and does not itself deploy, activate or scoop.
//! The unpublished reagent silo is loaded as a skyhook-owned entity; unrelated types and runtime state are not loaded.
use anyhow::{ensure, Context};
use infinity_core::consts::{dogma::{ATTR_CAPACITY, ATTR_DISALLOW_IN_EMPIRE_SPACE, ATTR_WARP_SCRAMBLE_RANGE, EFFECT_ANCHOR_DROP, EFFECT_ANCHOR_LIFT}, CATEGORY_DEPLOYABLE, GROUP_MOBILE_HOMES};
use serde_json::Value;
use std::collections::BTreeMap;
use crate::rows::space_components::ComponentRow;
use super::types::Types;
pub mod tractor;
pub mod cyno;
pub mod skyhooks;
pub mod mercenary_dens;
pub mod remaining;

/// SDE inventory group Mobile Warp Disruptor.
const GROUP_MOBILE_WARP_DISRUPTOR: i32 = 361;
/// SDE dgmAttributeTypes: anchoringDelay. Shared duration of anchorDrop and anchorLift.
const ATTR_ANCHORING_DELAY: i32 = 556;
/// SDE dgmAttributeTypes: disallowInHazardSystem.
const ATTR_DISALLOW_IN_HAZARD_SYSTEM: i32 = 5561;

/// One published type whose decay component the server will run.
#[derive(Clone, Debug)]
pub struct DecayDefinition {
    pub field_radius_m: f64,
    pub anchor_delay_ms: i64,
    pub decay_seconds: i64,
}

/// One published Mobile Homes type whose deploy, activate, cargoBay, fitting,
/// reinforce and decay components the server runs as one mechanism.
#[derive(Clone, Debug)]
pub struct DepotDefinition {
    /// `deploy.deployAtRange`: spawn distance ahead of the deploying ship.
    pub deploy_range_m: f64,
    /// `deploy.minDistanceFromOwnGroup`.
    pub own_group_m: f64,
    /// `deploy.minDistanceFromStargatesAndStations`.
    pub stargates_stations_m: f64,
    /// `deploy.minDistanceFromControlTower`.
    pub control_tower_m: f64,
    /// `deploy.minDistanceFromESS`, measured from the type-55914 ESS bank entity.
    pub ess_m: f64,
    /// `deploy.minDistanceFromMoonBeacon`, measured from the type-46329 beacon entity.
    pub moon_beacon_m: f64,
    /// `deploy.maxSecurityLevel`.
    pub max_security: f64,
    /// `activate.durationSeconds`: deploying to active delay.
    pub activate_seconds: i64,
    /// `reinforce.durationSeconds`: reinforced to vulnerable delay.
    pub reinforce_seconds: i64,
    /// `decay.durationSeconds`: natural expiry.
    pub decay_seconds: i64,
    /// `cargoBay.accessRange`: surface range the owner may open and move cargo.
    pub access_range_m: f64,
    /// `cargoBay.lootDropPercentage`: destroyed-cargo dice roll for later use.
    pub loot_drop_percent: i64,
    /// `fitting.range`: surface range the owner may refit at.
    pub fitting_range_m: f64,
    /// SDE type capacity: the depot hold volume in cubic metres.
    pub cargo_capacity_m3: f64,
}

#[derive(Default)]
pub struct SpaceComponents {
    decay: BTreeMap<i32, DecayDefinition>,
    depot: BTreeMap<i32, DepotDefinition>,
    tractor: BTreeMap<i32, tractor::TractorDefinition>,
    cyno: BTreeMap<i32, cyno::CynoDefinition>,
    remaining: BTreeMap<i32, remaining::RemainingDefinition>,
    skyhook: BTreeMap<i32, skyhooks::SkyhookDefinition>,
    silo: BTreeMap<i32, skyhooks::SiloDefinition>,
    mercenary_den: BTreeMap<i32, mercenary_dens::EmitAttackDefinition>,
}

impl SpaceComponents {
    /// Targeted startup reads of published deployables and the owned silo.
    pub fn component_types(types: &Types) -> impl Iterator<Item = &super::types::TypeData> {
        [GROUP_MOBILE_WARP_DISRUPTOR, GROUP_MOBILE_HOMES, tractor::GROUP_MOBILE_TRACTOR_UNIT, cyno::GROUP_MOBILE_CYNOSURAL_BEACON, cyno::GROUP_MOBILE_CYNOSURAL_INHIBITOR,
            infinity_core::consts::deployables::GROUP_MOBILE_MICRO_JUMP_UNIT, infinity_core::consts::deployables::GROUP_MOBILE_SCAN_INHIBITOR,
            infinity_core::consts::deployables::GROUP_MOBILE_OBSERVATORIES]
            .into_iter().flat_map(move |group| types.iter().filter(move |ty| ty.group_id == Some(group) && ty.published == Some(true)))
            .chain(types.iter().filter(|ty| ty.type_id == skyhooks::TYPE_REAGENT_SILO || (ty.type_id == skyhooks::TYPE_SKYHOOK && ty.published == Some(true))))
            .chain(types.iter().filter(|ty| ty.group_id == Some(infinity_core::consts::mercenary_dens::GROUP_MERCENARY_DEN) && ty.published == Some(true)))
    }

    /// Startup initialization only; publication follows all row validation.
    pub fn insert_definition(&mut self, type_id: i32, definition: ComponentDefinition) {
        match definition {
            ComponentDefinition::Decay(row) => { self.decay.insert(type_id, row); }
            ComponentDefinition::Depot(row) => { self.depot.insert(type_id, row); }
            ComponentDefinition::Tractor(row) => { self.tractor.insert(type_id, row); }
            ComponentDefinition::Cyno(row) => { self.cyno.insert(type_id, row); }
            ComponentDefinition::Remaining(row) => { self.remaining.insert(type_id, row); }
            ComponentDefinition::Skyhook(row) => { self.skyhook.insert(type_id, row); }
            ComponentDefinition::Silo(row) => { self.silo.insert(type_id, row); }
            ComponentDefinition::MercenaryDen(row) => { self.mercenary_den.insert(type_id, row); }
        }
    }

    pub fn decay(&self, type_id: i32) -> Option<&DecayDefinition> { self.decay.get(&type_id) }

    /// The typed Mobile Homes definition for one type, when published.
    pub fn depot(&self, type_id: i32) -> Option<&DepotDefinition> { self.depot.get(&type_id) }
    pub fn tractor(&self, type_id: i32) -> Option<&tractor::TractorDefinition> { self.tractor.get(&type_id) }
    pub fn cyno(&self, type_id: i32) -> Option<&cyno::CynoDefinition> { self.cyno.get(&type_id) }
    pub fn remaining(&self, type_id: i32) -> Option<&remaining::RemainingDefinition> { self.remaining.get(&type_id) }
    pub fn skyhook(&self, type_id: i32) -> Option<&skyhooks::SkyhookDefinition> { self.skyhook.get(&type_id) }
    pub fn silo(&self, type_id: i32) -> Option<&skyhooks::SiloDefinition> { self.silo.get(&type_id) }
    pub fn mercenary_den(&self, type_id: i32) -> Option<&mercenary_dens::EmitAttackDefinition> { self.mercenary_den.get(&type_id) }
    pub fn link_type_lists(&self) -> impl Iterator<Item = i64> + '_ { self.silo.values().map(|row| row.ship_type_list) }
    pub fn cargo_capacity(&self, type_id: i32) -> Option<f64> {
        self.depot(type_id).map(|row| row.cargo_capacity_m3)
            .or_else(|| self.tractor(type_id).map(|row| row.cargo_capacity_m3))
    }
}

/// One fully validated component profile, moved directly into the dataset index.
pub enum ComponentDefinition {
    Decay(DecayDefinition),
    Depot(DepotDefinition),
    Tractor(tractor::TractorDefinition),
    Cyno(cyno::CynoDefinition),
    Remaining(remaining::RemainingDefinition),
    Skyhook(skyhooks::SkyhookDefinition),
    Silo(skyhooks::SiloDefinition),
    MercenaryDen(mercenary_dens::EmitAttackDefinition),
}

impl ComponentDefinition {
    pub fn from_rows(rows: Vec<ComponentRow>, ty: &super::types::TypeData) -> anyhow::Result<Self> {
        let type_id = ty.type_id;
        let data = component_data(rows, type_id)?;
        if type_id == skyhooks::TYPE_SKYHOOK { return Ok(Self::Skyhook(skyhooks::skyhook(ty, &data)?)); }
        if type_id == skyhooks::TYPE_REAGENT_SILO { return Ok(Self::Silo(skyhooks::silo(&data)?)); }
        if ty.group_id == Some(infinity_core::consts::mercenary_dens::GROUP_MERCENARY_DEN) {
            return Ok(Self::MercenaryDen(mercenary_dens::definition(ty, &data)?));
        }
        if ty.group_id == Some(GROUP_MOBILE_WARP_DISRUPTOR) {
            let decay_row = data.get("decay").context("missing decay")?;
            ensure!(decay_row.get("enableInteractionExtensions").and_then(Value::as_i64) == Some(1), "decay extension flag");
            let radius = finite_integer(ty.attribute(ATTR_WARP_SCRAMBLE_RANGE).context("missing field radius")?)?;
            let delay = finite_integer(ty.attribute(ATTR_ANCHORING_DELAY).context("missing anchor delay")?)?;
            let seconds = integer(decay_row, "durationSeconds")?;
            ensure!(radius.is_finite() && radius > 0.0 && delay > 0.0 && seconds > 0, "invalid mobile disruptor numbers");
            ensure!(ty.category_id == Some(CATEGORY_DEPLOYABLE), "mobile disruptor category");
            ensure!(ty.effects().iter().any(|effect| effect.effect_id == EFFECT_ANCHOR_DROP), "missing anchorDrop");
            ensure!(ty.effects().iter().any(|effect| effect.effect_id == EFFECT_ANCHOR_LIFT), "missing anchorLift");
            ensure!(ty.attribute(ATTR_DISALLOW_IN_EMPIRE_SPACE) == Some(1.0), "missing empire refusal");
            ensure!(ty.attribute(ATTR_DISALLOW_IN_HAZARD_SYSTEM) == Some(1.0), "missing hazard refusal");
            let delay = i64::try_from(delay as u64).context("anchor delay overflow")?;
            Ok(Self::Decay(DecayDefinition { field_radius_m: radius, anchor_delay_ms: delay, decay_seconds: seconds }))
        } else if ty.group_id == Some(GROUP_MOBILE_HOMES) {
            Ok(Self::Depot(depot_definition(type_id, ty.category_id, ty.fit_attribute(ATTR_CAPACITY), &data)?))
        } else if matches!(ty.group_id, Some(cyno::GROUP_MOBILE_CYNOSURAL_BEACON | cyno::GROUP_MOBILE_CYNOSURAL_INHIBITOR)) {
            Ok(Self::Cyno(cyno::definition(ty, &data)?))
        } else if remaining::supported_group(ty.group_id) {
            Ok(Self::Remaining(remaining::definition(ty, &data)?))
        } else {
            ensure!(ty.group_id == Some(tractor::GROUP_MOBILE_TRACTOR_UNIT), "unsupported component type {type_id}");
            Ok(Self::Tractor(tractor::definition(ty, &data)?))
        }
    }
}

/// The one `spacecomponentsbytype` JSON document for `type_id`, validated in
/// shape and key like the classic component rows.
fn component_data(rows: Vec<ComponentRow>, type_id: i32) -> anyhow::Result<Value> {
    ensure!(rows.len() == 1, "spacecomponentsbytype {type_id} row count");
    let row = rows.into_iter().next().context("spacecomponentsbytype row")?;
    ensure!(row.key.as_deref() == Some(type_id.to_string().as_str()), "spacecomponentsbytype.key mismatch");
    let data: Value = serde_json::from_str(&row.data).context("spacecomponentsbytype.data")?;
    ensure!(integer(&data, "_key")? == i64::from(type_id), "spacecomponentsbytype._key mismatch");
    Ok(data)
}


/// The typed depot definition of one published Mobile Homes row. Deployment
/// gates this server cannot evaluate must be off in the component, matching the
/// fail-closed rule the sovereignty deploy definition already applies.
fn depot_definition(type_id: i32, category_id: Option<i32>, capacity: Option<f64>, data: &Value) -> anyhow::Result<DepotDefinition> {
    deployment_definition(type_id, category_id, capacity, data, true)
}

/// Common deploy/activate/cargo/decay parser. Optional depot mechanics are
/// absent for automatic tractors and never installed on their actor record.
fn deployment_definition(type_id: i32, category_id: Option<i32>, capacity: Option<f64>, data: &Value, depot: bool) -> anyhow::Result<DepotDefinition> {
    ensure!(category_id == Some(CATEGORY_DEPLOYABLE), "mobile depot {type_id} category");
    let decay_row = data.get("decay").context("missing decay")?;
    ensure!(decay_row.get("enableInteractionExtensions").and_then(Value::as_i64) == Some(1), "decay extension flag");
    let decay_seconds = integer(decay_row, "durationSeconds")?;
    ensure!(data.get("scoop").is_some(), "missing scoop component");
    let deploy = data.get("deploy").context("missing deploy")?;
    // Deployment gates the server has no authoritative producer for must be
    // off; `disallowInAbyssSpace` is unreachable because no abyssal solar
    // system actor can exist.
    for key in ["requiresFleet", "launchForOwnCorp", "requiresAlliance", "disallowIfCynoBlocked",
        "disallowInWarpDisruptedDungeon", "flagAsSuspectWhenDeployed", "isForPlayerOwnableSpace",
        "disallowInVoidSpace", "disallowInWormholeSpace", "disallowInTriglavianSpace"] {
        ensure!(integer(deploy, key)? == 0, "deploy.{key} gate has no producer");
    }
    ensure!(matches!(integer(deploy, "disallowInAbyssSpace")?, 0 | 1), "deploy.disallowInAbyssSpace");
    let deploy_range_m = number(deploy, "deployAtRange")?;
    let own_group_m = number(deploy, "minDistanceFromOwnGroup")?;
    let stargates_stations_m = number(deploy, "minDistanceFromStargatesAndStations")?;
    let control_tower_m = number(deploy, "minDistanceFromControlTower")?;
    let ess_m = number(deploy, "minDistanceFromESS")?;
    let moon_beacon_m = deploy.get("minDistanceFromMoonBeacon").map(|_| number(deploy, "minDistanceFromMoonBeacon")).transpose()?.unwrap_or(0.0);
    let max_security = number(deploy, "maxSecurityLevel")?;
    ensure!(deploy_range_m > 0.0 && own_group_m >= 0.0 && ess_m >= 0.0 && stargates_stations_m >= 0.0
        && control_tower_m >= 0.0 && moon_beacon_m >= 0.0 && max_security > 0.0
        && [deploy_range_m, own_group_m, ess_m, stargates_stations_m, control_tower_m, moon_beacon_m, max_security]
            .iter().all(|value| value.is_finite()), "invalid mobile depot deploy numbers");
    let activate = data.get("activate").context("missing activate")?;
    let activate_seconds = integer(activate, "durationSeconds")?;
    let reinforce_seconds = if depot { integer(data.get("reinforce").context("missing reinforce")?, "durationSeconds")? } else { 0 };
    ensure!(activate_seconds > 0 && (!depot || reinforce_seconds > 0) && decay_seconds > 0, "invalid deployable durations");
    let cargo_bay = data.get("cargoBay").context("missing cargoBay")?;
    let access_range_m = number(cargo_bay, "accessRange")?;
    let loot_drop_percent = integer(cargo_bay, "lootDropPercentage")?;
    ensure!(access_range_m.is_finite() && access_range_m > 0.0 && (0..=100).contains(&loot_drop_percent)
        && integer(cargo_bay, "allowUserAdd")? == i64::from(depot) && integer(cargo_bay, "allowUserTake")? == 1
        && integer(cargo_bay, "allowFreeForAll")? == 0 && integer(cargo_bay, "applyLootRights")? == 0
        && integer(cargo_bay, "destroyAllDeposits")? == 0 && integer(cargo_bay, "dropNonDestroyedItems")? == 1,
        "invalid mobile depot cargoBay");
    let fitting_range_m = if depot { number(data.get("fitting").context("missing fitting")?, "range")? } else { 0.0 };
    ensure!(fitting_range_m.is_finite() && (!depot || fitting_range_m > 0.0), "invalid fitting range");
    let dogmatic = data.get("dogmatic").context("missing dogmatic")?;
    ensure!(integer(dogmatic, "isPersisted")? == 1, "mobile depot {type_id} must persist");
    let cargo_capacity_m3 = capacity.context("missing depot capacity")?;
    ensure!(cargo_capacity_m3.is_finite() && cargo_capacity_m3 > 0.0, "invalid mobile depot capacity");
    Ok(DepotDefinition {
        deploy_range_m, own_group_m, stargates_stations_m, control_tower_m, ess_m, moon_beacon_m,
        max_security, activate_seconds, reinforce_seconds, decay_seconds,
        access_range_m, loot_drop_percent, fitting_range_m, cargo_capacity_m3,
    })
}

fn integer(value: &Value, key: &str) -> anyhow::Result<i64> {
    match value.get(key) {
        Some(Value::Number(number)) if number.as_i64().is_some() => Ok(number.as_i64().unwrap_or(0)),
        _ => anyhow::bail!("{key} must be an integer"),
    }
}

fn number(value: &Value, key: &str) -> anyhow::Result<f64> {
    match value.get(key) {
        Some(Value::Number(number)) => Ok(number.as_f64().unwrap_or(f64::NAN)),
        _ => anyhow::bail!("{key} must be a number"),
    }
}

fn finite_integer(value: f64) -> anyhow::Result<f64> {
    if value.is_finite() && value > 0.0 && value.fract() == 0.0 { Ok(value) } else { anyhow::bail!("attribute must be a positive finite integer") }
}

#[cfg(test)]
mod tests;
