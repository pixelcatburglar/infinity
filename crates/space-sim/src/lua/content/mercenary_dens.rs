//! Immutable personal mercenary-den economy compiled from authored Lua and JSON.
//! Mirrors sovereignty/mercenaryden/client/data definitions and spacecomponents'
//! mercenaryDen policy. Startup validates published SDE types and real capacity;
//! combat HP/resistances stay in the evaluated dogma fit, never in this package.
//! Tactical activities are a separate content domain, not empty economy records.
//! Seneschal patrol composition is server-authored; NPC corp, combat dogma and
//! zero-bounty eligibility are validated against the real startup SDE.
use infinity_config::lua::LuaConfig;
use mlua::{Lua, Table, Value};
use serde::{Deserialize, Serialize};

pub(crate) const NAMESPACE: &str = "mercenary_dens";
pub(super) const COMPILER_IDENTITY: &str = "mercenary-den-economy-v1";

/// Public evolution definition: five stages and levels zero through one hundred.
const STAGE_COUNT: usize = 5;
const MAX_LEVEL: i64 = 100;
/// Public percentage representation used by workforce and development bonuses.
const PERCENT: i64 = 100;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stage {
    /// Inclusive evolution level bounds; vector position is the protocol stage.
    pub minimum: i64,
    pub maximum: i64,
    pub yield_min: i64,
    pub yield_max: i64,
    pub workforce_percent: i64,
}
/// Server-authored defensive roster; combat attributes remain entirely in SDE.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatrolShip {
    pub type_id: i32,
    pub count: i64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Patrol {
    pub den_type: i32,
    pub corporation: i64,
    pub ships: Vec<PatrolShip>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub version: String,
    pub den_types: Vec<i32>,
    pub skill_type: i32,
    pub infomorph_type: i32,
    pub absolute_maximum: i64,
    pub dens_per_skill_level: i64,
    pub activation_seconds: i64,
    pub deployment_range_m: f64,
    pub fitting_range_m: f64,
    pub skyhook_range_m: f64,
    pub own_group_range_m: f64,
    pub control_tower_range_m: f64,
    pub max_security: f64,
    pub launch_flags: Vec<i32>,
    pub evolution_seconds: i64,
    pub production_seconds: i64,
    pub capacity: i64,
    pub reinforcement_seconds: i64,
    /// Uniform signed jitter half-width, not the native total window width.
    pub jitter_seconds: i64,
    pub stages: Vec<Stage>,
    pub patrols: Vec<Patrol>,
}
fn invalid(detail: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(format!("invalid mercenary-den policy: {detail}"))
}
pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig, sde: &infinity_sde::Sde) -> mlua::Result<Policy> {
    let input = super::super::json::decode(lua, serde_json::from_slice(data).map_err(mlua::Error::external)?, NAMESPACE, 0)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local policy = (function()\n{source}\nend)(); return policy.Compile(input)");
    let Value::Table(result) = super::policy::run_closed(lua, &wrapper, config, (input,), None)? else { return Err(invalid("Compile result")); };
    let integer = |key: &str| -> mlua::Result<i64> {
        match result.get::<Value>(key)? { Value::Integer(value) => Ok(value), _ => Err(invalid(key)) }
    };
    let mut stages = Vec::new();
    for row in result.get::<Table>("stages")?.sequence_values::<Table>() {
        let row = row?;
        let get = |key: &str| -> mlua::Result<i64> { match row.get::<Value>(key)? { Value::Integer(value) => Ok(value), _ => Err(invalid(key)) } };
        stages.push(Stage { minimum: get("minimum")?, maximum: get("maximum")?, yield_min: get("yield_min")?, yield_max: get("yield_max")?, workforce_percent: get("workforce_percent")? });
    }
    let mut patrols = Vec::new();
    for row in result.get::<Table>("patrols")?.sequence_values::<Table>() {
        let row = row?;
        let mut ships = Vec::new();
        for ship in row.get::<Table>("ships")?.sequence_values::<Table>() {
            let ship = ship?;
            let Value::Integer(count) = ship.get::<Value>("count")? else { return Err(invalid("patrol count")); };
            ships.push(PatrolShip { type_id: ship.get("type_id")?, count });
        }
        patrols.push(Patrol { den_type: row.get("den_type")?, corporation: row.get("corporation")?, ships });
    }
    let policy = Policy {
        version: super::string(&result, "version")?,
        den_types: result.get::<Table>("den_types")?.sequence_values::<i32>().collect::<mlua::Result<_>>()?,
        skill_type: i32::try_from(integer("skill_type")?).map_err(mlua::Error::external)?,
        infomorph_type: i32::try_from(integer("infomorph_type")?).map_err(mlua::Error::external)?,
        absolute_maximum: integer("absolute_maximum")?, dens_per_skill_level: integer("dens_per_skill_level")?,
        activation_seconds: integer("activation_seconds")?, deployment_range_m: result.get("deployment_range_m")?, fitting_range_m: result.get("fitting_range_m")?,
        skyhook_range_m: result.get("skyhook_range_m")?, own_group_range_m: result.get("own_group_range_m")?,
        control_tower_range_m: result.get("control_tower_range_m")?, max_security: result.get("max_security")?,
        launch_flags: result.get::<Table>("launch_flags")?.sequence_values::<i32>().collect::<mlua::Result<_>>()?,
        evolution_seconds: integer("evolution_seconds")?, production_seconds: integer("production_seconds")?, capacity: integer("capacity")?,
        reinforcement_seconds: integer("reinforcement_seconds")?, jitter_seconds: integer("jitter_seconds")?, stages,
        patrols,
    };
    validate(&policy, version)?;
    references(&policy, sde)?;
    Ok(policy)
}
fn validate(policy: &Policy, version: &str) -> mlua::Result<()> {
    if version.is_empty() || policy.version != version || policy.den_types.is_empty()
        || policy.den_types.iter().any(|id| *id <= 0) || policy.skill_type <= 0 || policy.infomorph_type <= 0
        || policy.den_types.iter().collect::<std::collections::BTreeSet<_>>().len() != policy.den_types.len()
        || policy.absolute_maximum <= 0 || policy.dens_per_skill_level <= 0 || policy.capacity <= 0
        || policy.activation_seconds <= 0 || policy.evolution_seconds <= 0 || policy.production_seconds <= 0
        || policy.reinforcement_seconds <= policy.jitter_seconds || policy.jitter_seconds < 0
        || !policy.deployment_range_m.is_finite() || policy.deployment_range_m <= 0.0
        || [policy.skyhook_range_m, policy.own_group_range_m, policy.control_tower_range_m].iter().any(|range| !range.is_finite() || *range <= 0.0)
        || !policy.max_security.is_finite()
        || policy.launch_flags.is_empty() || policy.launch_flags.iter().any(|flag| ![infinity_core::consts::FLAG_CARGO, infinity_core::consts::FLAG_FLEET_HANGAR].contains(flag))
        || !policy.fitting_range_m.is_finite() || policy.fitting_range_m <= 0.0 || policy.stages.len() != STAGE_COUNT {
        return Err(invalid("identity, timers or capacity"));
    }
    let mut next = 0;
    for stage in &policy.stages {
        if stage.minimum != next || stage.maximum < stage.minimum || stage.yield_min <= 0 || stage.yield_max < stage.yield_min
            || !(0..=PERCENT).contains(&stage.workforce_percent) { return Err(invalid("stage bounds or production")); }
        next = stage.maximum.checked_add(1).ok_or_else(|| invalid("stage overflow"))?;
    }
    if next != MAX_LEVEL + 1 { return Err(invalid("evolution level coverage")); }
    let mut patrol_types = std::collections::BTreeSet::new();
    for patrol in &policy.patrols {
        if !policy.den_types.contains(&patrol.den_type) || !patrol_types.insert(patrol.den_type)
            || patrol.corporation <= 0 || patrol.ships.is_empty()
            || patrol.ships.iter().any(|ship| ship.type_id <= 0 || ship.count <= 0) {
            return Err(invalid("patrol identity or roster"));
        }
    }
    Ok(())
}
/// Only activation interprets today's static dataset. Historical packages retain
/// their original compiled terms and never acquire new type/capacity meanings.
pub(super) fn references(policy: &Policy, sde: &infinity_sde::Sde) -> mlua::Result<()> {
    let published = |id| sde.types.get(id).filter(|ty| ty.published == Some(true)).ok_or_else(|| invalid(format!("missing published type {id}")));
    if published(policy.skill_type)?.category_id != Some(infinity_core::consts::CATEGORY_SKILL) {
        return Err(invalid("management type is not a skill"));
    }
    let product = published(policy.infomorph_type)?;
    let volume = product.volume.filter(|value| value.is_finite() && *value > 0.0).ok_or_else(|| invalid("product volume"))?;
    for id in &policy.den_types {
        let ty = published(*id)?;
        if ty.group_id != Some(infinity_core::consts::mercenary_dens::GROUP_MERCENARY_DEN) {
            return Err(invalid("type is not a mercenary den"));
        }
        let capacity = ty.capacity.filter(|value| value.is_finite() && *value > 0.0).ok_or_else(|| invalid("den capacity"))?;
        if (capacity / volume).floor() != policy.capacity as f64 { return Err(invalid("capacity differs from actual SDE")); }
    }
    for patrol in &policy.patrols {
        if sde.npc_corporations.get(patrol.corporation).is_none() { return Err(invalid("patrol NPC corporation")); }
        for ship in &patrol.ships {
            use infinity_core::consts::{CATEGORY_ENTITY, dogma::{ATTR_ENTITY_KILL_BOUNTY, ATTR_STRUCTURE_HP, ATTR_ENTITY_MISSILE_TYPE}};
            let ty = sde.types.get(ship.type_id).ok_or_else(|| invalid("missing patrol NPC type"))?;
            let attribute = |id| ty.attribute(id).or_else(|| sde.dogma.attribute(id).and_then(|row| row.default_value));
            if ty.category_id != Some(CATEGORY_ENTITY) || attribute(ATTR_ENTITY_KILL_BOUNTY) != Some(0.0)
                || !ty.radius.is_some_and(|radius| radius.is_finite() && radius > 0.0)
                || !attribute(ATTR_STRUCTURE_HP).is_some_and(|hp| hp.is_finite() && hp > 0.0) {
                return Err(invalid("patrol NPC category, bounty, radius or structure dogma"));
            }
            if let Some(missile) = attribute(ATTR_ENTITY_MISSILE_TYPE).filter(|id| *id > 0.0) {
                if !missile.is_finite() || missile.fract() != 0.0 || missile > f64::from(i32::MAX)
                    || sde.types.get(missile as i32).is_none() { return Err(invalid("patrol NPC missile type")); }
            }
        }
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained { authored: Vec<u8>, compiled: Policy }
pub(super) fn retained_data(authored: Vec<u8>, compiled: Policy) -> mlua::Result<Vec<u8>> {
    serde_json::to_vec(&Retained { authored, compiled }).map_err(mlua::Error::external)
}
pub(super) fn rebuild(data: &[u8], version: &str) -> mlua::Result<Policy> {
    let retained: Retained = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    validate(&retained.compiled, version)?;
    Ok(retained.compiled)
}
pub(crate) fn decode_retained(row: &super::pack::PackageData, config: &LuaConfig) -> anyhow::Result<Policy> {
    super::verify_row(row, config.data_file_limit_bytes)?;
    anyhow::ensure!(row.namespace == NAMESPACE, "invalid mercenary-den namespace");
    Ok(rebuild(&row.data, &row.version)?)
}
#[cfg(all(test, feature = "tests-lua"))]
mod tests;
