//! Carrier fighter definitions compiled by the authored Lua policy.
//! The policy receives the publisher's raw original records: ability attributes
//! (`targetMode`, security, force field, graphics) and type ability slots with
//! their optional charge round and cooldown. Rust resolves each referenced
//! ability to its client-declared dogma effect and validates the real operand
//! closure against the Sde; a list of identifiers is never accepted as proof of
//! an operand. `messages.lua` is compiled and retained with the same package.
//! Standup classes are diagnostic. Runtime slots are the three carrier classes.

use std::collections::{BTreeMap, BTreeSet};
use mlua::{Lua, Table, Value};
use serde::Serialize;
use infinity_core::consts::{dogma::{EFFECT_EXCLUDED_6431, EFFECT_EXCLUDED_6434, EFFECT_EXCLUDED_6435, EFFECT_EXCLUDED_6436, EFFECT_EXCLUDED_6437, EFFECT_EXCLUDED_6439, EFFECT_EXCLUDED_6440, EFFECT_EXCLUDED_6441, EFFECT_EXCLUDED_6442, EFFECT_EXCLUDED_6464, EFFECT_EXCLUDED_6465, EFFECT_EXCLUDED_6485, EFFECT_EXCLUDED_6554}, fighters::{GROUP_HEAVY_FIGHTER, GROUP_LIGHT_FIGHTER, GROUP_STRUCTURE_HEAVY_FIGHTER, GROUP_STRUCTURE_LIGHT_FIGHTER, GROUP_STRUCTURE_SUPPORT_FIGHTER, GROUP_SUPPORT_FIGHTER}};
use infinity_core::hash::sha256_hex;
use infinity_config::lua::LuaConfig;
use super::policy;

pub(crate) const NAMESPACE: &str = "fighters";
/// The six original classes; only the three carrier classes get a runtime slot spec.
const CLASSES: [&str; 6] = ["LIGHT", "SUPPORT", "HEAVY", "STANDUP_LIGHT", "STANDUP_SUPPORT", "STANDUP_HEAVY"];
const CARRIER_CLASSES: [&str; 3] = ["LIGHT", "SUPPORT", "HEAVY"];
/// Client `fighters/__init__.py` target modes.
const TARGET_MODES: [&str; 3] = ["untargeted", "itemTargeted", "pointTargeted"];
/// Client `fighters/storages.py` slot names, in ability-slot order.
const SLOTS: [&str; 3] = ["abilitySlot0", "abilitySlot1", "abilitySlot2"];

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Slot {
    pub slot: i16,
    pub ability_id: i64,
    pub effect_id: i32,
    pub target_mode: String,
    pub charges: Option<i32>,
    pub rearm_seconds: Option<f64>,
    pub cooldown_seconds: Option<f64>,
    pub disallow_high_sec: bool,
    pub disallow_low_sec: bool,
    /// Client `allowInForceField`; absent in the current cache, never invented.
    pub allow_in_force_field: Option<bool>,
    pub turret_graphic_id: Option<i32>,
    /// Skill types the effect's modifiers are gated on, from the Sde.
    pub required_skill_ids: Vec<i32>,
    /// Duration, range, falloff, resistance and modifier attributes of the effect.
    pub operand_attribute_ids: Vec<i32>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FighterType {
    pub type_id: i32,
    pub class_name: String,
    pub slots: Vec<Slot>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Definitions {
    pub version: String,
    pub stage_seconds: [i64; 4],
    pub shield_only: bool,
    pub subhit_spill: bool,
    pub independent_turret_rolls: bool,
    pub aoe_applications: i64,
    pub carrier: Vec<FighterType>,
    pub class_counts: Vec<(String, u64)>,
    pub unused_ability_ids: Vec<i64>,
    pub messages: BTreeMap<String, String>,
    pub tube_repairs_survivors_only: bool,
    pub tube_replenishes_charges_only: bool,
    pub space_rearm: bool,
    pub service_cost: bool,
    pub cooldown_from_first_success: bool,
    pub retain_cooldown_across_unload: bool,
    pub leave_abandons_unlanded: bool,
    pub scoop_after_control_loss_only: bool,
}

fn class_name(group: i32) -> Option<&'static str> {
    Some(match group {
        GROUP_LIGHT_FIGHTER => "LIGHT", GROUP_SUPPORT_FIGHTER => "SUPPORT", GROUP_HEAVY_FIGHTER => "HEAVY",
        GROUP_STRUCTURE_LIGHT_FIGHTER => "STANDUP_LIGHT", GROUP_STRUCTURE_SUPPORT_FIGHTER => "STANDUP_SUPPORT", GROUP_STRUCTURE_HEAVY_FIGHTER => "STANDUP_HEAVY",
        _ => return None,
    })
}

/// Client `fighters/abilityAttributes.py`: referenced abilities resolve to these
/// carrier effect families. Metadata-only abilities stay unresolved by design.
fn effect(ability: i64) -> Option<i32> {
    Some(match ability {
        2 => EFFECT_EXCLUDED_6435, 4 => EFFECT_EXCLUDED_6441, 5 => EFFECT_EXCLUDED_6442, 7 => EFFECT_EXCLUDED_6485,
        9 => EFFECT_EXCLUDED_6440, 10 => EFFECT_EXCLUDED_6436, 11 => EFFECT_EXCLUDED_6434, 12 => EFFECT_EXCLUDED_6437,
        13 => EFFECT_EXCLUDED_6439, 16 => EFFECT_EXCLUDED_6464, 18..=21 | 29..=36 => EFFECT_EXCLUDED_6431,
        22..=27 | 44 | 45 => EFFECT_EXCLUDED_6465, 38 => EFFECT_EXCLUDED_6554,
        _ => return None,
    })
}

fn table(value: Value, key: &str) -> mlua::Result<Table> {
    match value { Value::Table(table) => Ok(table), _ => Err(mlua::Error::runtime(format!("fighter field {key} must be a table"))) }
}

fn integer(table: &Table, key: &str) -> mlua::Result<i64> {
    match table.get::<Value>(key)? { Value::Integer(value) => Ok(value), _ => Err(mlua::Error::runtime(format!("fighter field {key} must be an integer"))) }
}

fn positive(table: &Table, key: &str) -> mlua::Result<i64> {
    let value = integer(table, key)?;
    if value <= 0 { return Err(mlua::Error::runtime(format!("fighter field {key} must be a positive integer"))); }
    Ok(value)
}

fn boolean(table: &Table, key: &str) -> mlua::Result<bool> {
    match table.get::<Value>(key)? { Value::Boolean(value) => Ok(value), _ => Err(mlua::Error::runtime(format!("fighter field {key} must be a boolean"))) }
}

fn seconds(value: Value, key: &str) -> mlua::Result<f64> {
    let value = match value { Value::Integer(value) => value as f64, Value::Number(value) => value, _ => return Err(mlua::Error::runtime(format!("fighter field {key} must be a finite nonnegative number"))) };
    if !value.is_finite() || value < 0.0 { return Err(mlua::Error::runtime(format!("fighter field {key} must be a finite nonnegative number"))); }
    Ok(value)
}

fn optional_integer(table: &Table, key: &str) -> mlua::Result<Option<i32>> {
    match table.get::<Value>(key)? {
        Value::Nil => Ok(None),
        Value::Integer(value) if (1..=i32::MAX as i64).contains(&value) => Ok(Some(value as i32)),
        _ => Err(mlua::Error::runtime(format!("fighter field {key} must be a positive integer"))),
    }
}

/// Optional source value: absent stays `None`; present must be well formed.
fn optional_boolean(table: &Table, key: &str) -> mlua::Result<Option<bool>> {
    match table.get::<Value>(key)? { Value::Nil => Ok(None), Value::Boolean(value) => Ok(Some(value)), _ => Err(mlua::Error::runtime(format!("fighter field {key} must be a boolean"))) }
}

fn optional_seconds(table: &Table, key: &str) -> mlua::Result<Option<f64>> {
    match table.get::<Value>(key)? { Value::Nil => Ok(None), value => seconds(value, key).map(Some) }
}

/// Reads one approved policy flag from the Lua result and the authored policy.
fn approved(result: &Table, authored: &serde_json::Value, key: &str, expected: bool) -> mlua::Result<bool> {
    let value = boolean(result, key)?;
    if value != expected || authored.get(key).and_then(serde_json::Value::as_bool) != Some(expected) {
        return Err(mlua::Error::runtime(format!("fighter policy {key} is not the approved one")));
    }
    Ok(value)
}

fn bytes(value: &serde_json::Value, name: &str) -> mlua::Result<Vec<u8>> {
    value.as_array().ok_or_else(|| mlua::Error::runtime(format!("retained fighter {name}")))?.iter()
        .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or_else(|| mlua::Error::runtime(format!("retained fighter {name}"))))
        .collect()
}

/// How one fighter-family operand is referenced.
#[derive(Clone, Copy, PartialEq)]
enum Reference {
    /// A value the fighter type or the dogma attribute default must supply.
    Value,
    /// A pointer to another dogma attribute, read from the fighter type.
    AttributePointer,
    /// A pointer to an inventory type, read from the fighter type.
    TypePointer,
}

struct Operand { attribute: i32, reference: Reference }
const fn value(attribute: i32) -> Operand { Operand { attribute, reference: Reference::Value } }
const fn attribute_pointer(attribute: i32) -> Operand { Operand { attribute, reference: Reference::AttributePointer } }
const fn type_pointer(attribute: i32) -> Operand { Operand { attribute, reference: Reference::TypePointer } }

/// Client `dogma/const.py` fighter ability operands. These are protocol ids,
/// never values; the Sde is the only source of effective numbers.
const ATTR_ATTACK_MISSILE: [Operand; 12] = [
    value(2227), value(2228), value(2229), value(2230), value(2226), value(2233),
    value(2231), value(2232), value(2234), value(2235), value(2236), value(2237),
];
const ATTR_MISSILES: [Operand; 12] = [
    value(2131), value(2132), value(2133), value(2134), value(2130), value(2182),
    value(2125), value(2126), value(2127), value(2128), value(2149), attribute_pointer(2170),
];
const ATTR_AFTERBURNER: [Operand; 2] = [value(2151), value(2158)];
const ATTR_MICROWARPDRIVE: [Operand; 3] = [value(2152), value(2153), value(2157)];
const ATTR_EVASION: [Operand; 7] = [value(2123), value(2224), value(2225), value(2118), value(2119), value(2120), value(2121)];
const ATTR_MICROJUMP: [Operand; 3] = [value(2154), value(2155), value(2156)];
const ATTR_WEB: [Operand; 6] = [value(2183), value(2186), value(2187), value(2184), value(2185), attribute_pointer(2188)];
const ATTR_DISRUPTION: [Operand; 4] = [value(2203), value(2204), value(2205), value(2206)];
const ATTR_TACKLE: [Operand; 5] = [value(2238), value(2239), value(2242), value(2243), value(2425)];
const ATTR_ECM: [Operand; 9] = [value(2220), value(2221), value(2222), value(2246), value(2247), value(2248), value(2249), value(2251), attribute_pointer(2252)];
const ATTR_NEUT: [Operand; 5] = [value(2208), value(2209), value(2210), value(2211), attribute_pointer(2207)];
const ATTR_BOMB: [Operand; 1] = [type_pointer(2324)];
/// Kamikaze keeps its three dedicated channels and the actual consumer's
/// ordinary thermal channel; the dedicated thermal row is a recorded divergence.
const ATTR_KAMIKAZE: [Operand; 8] = [
    value(2330), value(2325), value(2327), value(2328), value(118), value(2329),
    attribute_pointer(2432), value(2433),
];
/// Client `dogma/const.py` `effectBombLaunching`: the bomb's real launch effect.
const EFFECT_BOMB_LAUNCHING: i32 = 2971;

/// The real operand references each carrier family must supply.
fn family_operands(effect_id: i32) -> &'static [Operand] {
    match effect_id {
        EFFECT_EXCLUDED_6465 => &ATTR_ATTACK_MISSILE,
        EFFECT_EXCLUDED_6431 => &ATTR_MISSILES,
        EFFECT_EXCLUDED_6440 => &ATTR_AFTERBURNER,
        EFFECT_EXCLUDED_6441 => &ATTR_MICROWARPDRIVE,
        EFFECT_EXCLUDED_6439 => &ATTR_EVASION,
        EFFECT_EXCLUDED_6442 => &ATTR_MICROJUMP,
        EFFECT_EXCLUDED_6435 => &ATTR_WEB,
        EFFECT_EXCLUDED_6436 => &ATTR_DISRUPTION,
        EFFECT_EXCLUDED_6464 => &ATTR_TACKLE,
        EFFECT_EXCLUDED_6437 => &ATTR_ECM,
        EFFECT_EXCLUDED_6434 => &ATTR_NEUT,
        EFFECT_EXCLUDED_6485 => &ATTR_BOMB,
        EFFECT_EXCLUDED_6554 => &ATTR_KAMIKAZE,
        _ => &[],
    }
}

/// Converts an operand reading without truncation or saturation: finite,
/// integral, nonnegative and within `i32`. Zero is the client's unset sentinel.
fn pointer(value: f64, attribute: i32) -> mlua::Result<Option<i32>> {
    infinity_sde::dogma::python_effects::fighters::pointer(value)
        .map_err(|()| mlua::Error::runtime(format!("fighter operand {attribute} is not a finite nonnegative integer")))
}

/// Resolves one effect's real operand graph: the effect's declared
/// duration/range/falloff/resistance attributes, every modifier attribute and
/// skill filter, and the family's client-declared operands. Each attribute must
/// exist in the Sde; each family operand must resolve through the fighter type
/// or a dogma default, and each pointer must point at a real attribute or type.
fn closure(dogma: &infinity_sde::dogma::Dogma, types: &infinity_sde::types::Types, type_id: i32, effect_id: i32) -> mlua::Result<(Vec<i32>, Vec<i32>)> {
    let effect = dogma.effect(effect_id).ok_or_else(|| mlua::Error::runtime("fighter effect is not in the SDE"))?;
    let mut attributes = BTreeSet::new();
    for id in [effect.duration_attribute_id, effect.range_attribute_id, effect.falloff_attribute_id, effect.resistance_attribute_id] {
        if let Some(id) = id.filter(|id| *id > 0) { attributes.insert(id); }
    }
    let mut skills = BTreeSet::new();
    for modifier in effect.modifiers() {
        for id in [modifier.modified, modifier.modifying] {
            if id > 0 { attributes.insert(id); }
        }
        if let Some(skill) = modifier.skill.filter(|skill| *skill > 0) { skills.insert(skill); }
    }
    let operands = family_operands(effect_id);
    for operand in operands { attributes.insert(operand.attribute); }
    for id in &attributes {
        if dogma.attribute(*id).is_none() { return Err(mlua::Error::runtime(format!("fighter operand attribute {id} is not in the SDE"))); }
    }
    for operand in operands {
        let declared = dogma.attribute(operand.attribute).and_then(|attribute| attribute.default_value);
        let reading = types.attribute(type_id, operand.attribute).or(declared);
        match operand.reference {
            Reference::Value => {
                if !reading.is_some_and(f64::is_finite) {
                    return Err(mlua::Error::runtime(format!("fighter operand {} has no finite type value or dogma default", operand.attribute)));
                }
            }
            // A pointer that is absent or zero is the client's "unset" form; a
            // present nonzero value must resolve to a real attribute.
            Reference::AttributePointer => {
                if let Some(id) = reading.map(|value| pointer(value, operand.attribute)).transpose()?.flatten() {
                    if dogma.attribute(id).is_none() {
                        return Err(mlua::Error::runtime(format!("fighter operand {} does not point at a dogma attribute", operand.attribute)));
                    }
                }
            }
            // A required type reference must name a real type that itself
            // declares the family's real profile effect.
            Reference::TypePointer => {
                let id = pointer(reading.ok_or_else(|| mlua::Error::runtime(format!("fighter operand {} has no type reference", operand.attribute)))?, operand.attribute)?
                    .ok_or_else(|| mlua::Error::runtime(format!("fighter operand {} has no type reference", operand.attribute)))?;
                if types.get(id).is_none() {
                    return Err(mlua::Error::runtime(format!("fighter operand {} does not point at an inventory type", operand.attribute)));
                }
                if !types.effects(id).iter().any(|effect| effect.effect_id == EFFECT_BOMB_LAUNCHING) {
                    return Err(mlua::Error::runtime("fighter bomb type does not declare the bomb launch effect"));
                }
            }
        }
    }
    for skill in &skills {
        if types.get(*skill).is_none() { return Err(mlua::Error::runtime(format!("fighter effect required skill {skill} is not in the SDE"))); }
    }
    Ok((attributes.into_iter().collect(), skills.into_iter().collect()))
}

/// Activation-phase reference revalidation for a retained package, so a reused
/// canonical package cannot bypass the Sde checks with a drifted Sde.
pub(super) fn validate(definitions: &Definitions, sde: &infinity_sde::Sde) -> mlua::Result<()> {
    for fighter in &definitions.carrier {
        let group = sde.types.get(fighter.type_id).and_then(|ty| ty.group_id)
            .ok_or_else(|| mlua::Error::runtime("fighter type is not in the SDE"))?;
        if class_name(group) != Some(fighter.class_name.as_str()) {
            return Err(mlua::Error::runtime("fighter type group does not match its class"));
        }
        for slot in &fighter.slots {
            if effect(slot.ability_id) != Some(slot.effect_id) {
                return Err(mlua::Error::runtime("fighter ability effect does not match"));
            }
            let (operands, skills) = closure(&sde.dogma, &sde.types, fighter.type_id, slot.effect_id)?;
            if operands != slot.operand_attribute_ids || skills != slot.required_skill_ids {
                return Err(mlua::Error::runtime("retained fighter operands do not match the SDE"));
            }
        }
    }
    Ok(())
}

/// Reads one type row's ability slots. Slots are a contiguous prefix; each must
/// reference a published ability definition and carry at most one charge round.
fn slots(definitions: &BTreeMap<i64, Table>, data: &Table, sde: Option<&infinity_sde::Sde>, type_id: i32) -> mlua::Result<Vec<Slot>> {
    let mut declared = Vec::new();
    for name in SLOTS {
        match data.get::<Value>(name)? {
            Value::Nil => continue,
            Value::Table(entry) => declared.push((name, entry)),
            _ => return Err(mlua::Error::runtime(format!("fighter slot {name} must be a table"))),
        }
    }
    if SLOTS.iter().zip(&declared).any(|(name, (declared, _))| name != declared) {
        return Err(mlua::Error::runtime("fighter slots must be a contiguous prefix"));
    }
    let mut result = Vec::with_capacity(declared.len());
    for (index, (name, entry)) in declared.into_iter().enumerate() {
        let ability_id = positive(&entry, "abilityID")?;
        let definition = definitions.get(&ability_id).ok_or_else(|| mlua::Error::runtime(format!("fighter {name} has no published ability definition")))?;
        let effect_id = effect(ability_id).ok_or_else(|| mlua::Error::runtime("referenced fighter ability has no approved effect"))?;
        let (operand_attribute_ids, required_skill_ids) = match sde {
            Some(sde) => closure(&sde.dogma, &sde.types, type_id, effect_id)?,
            None => (Vec::new(), Vec::new()),
        };
        let charges = match entry.get::<Value>("charges")? {
            Value::Nil => None,
            value => {
                let charges = table(value, "charges")?;
                let count = integer(&charges, "chargeCount")?;
                // The source count is the static maximum rounds; an exhausted
                // runtime round is the ability state's `remaining`, never this.
                if !(1..=i32::MAX as i64).contains(&count) { return Err(mlua::Error::runtime("fighter chargeCount must be a positive integer")); }
                if charges.get::<Value>("rearmTimeSeconds")? == Value::Nil { return Err(mlua::Error::runtime("fighter charges must carry rearmTimeSeconds")); }
                let rearm = seconds(charges.get("rearmTimeSeconds")?, "rearmTimeSeconds")?;
                Some((count as i32, rearm))
            }
        };
        result.push(Slot {
            slot: index as i16,
            ability_id,
            effect_id,
            target_mode: definition.get::<String>("targetMode")?,
            charges: charges.map(|(count, _)| count),
            rearm_seconds: charges.map(|(_, rearm)| rearm),
            cooldown_seconds: optional_seconds(&entry, "cooldownSeconds")?,
            disallow_high_sec: boolean(definition, "disallowInHighSec")?,
            disallow_low_sec: boolean(definition, "disallowInLowSec")?,
            allow_in_force_field: optional_boolean(definition, "allowInForceField")?,
            turret_graphic_id: optional_integer(definition, "turretGraphicID")?,
            required_skill_ids,
            operand_attribute_ids,
        });
    }
    Ok(result)
}

pub(super) fn compile(lua: &Lua, source: &[u8], authored: &[u8], dataset: &[u8], messages: &[u8], config: &LuaConfig, sde: Option<&infinity_sde::Sde>) -> mlua::Result<Definitions> {
    let texts = super::messages(lua, messages, config)?;
    let authored_value: serde_json::Value = serde_json::from_slice(authored).map_err(mlua::Error::external)?;
    let envelope: serde_json::Value = serde_json::from_slice(dataset).map_err(mlua::Error::external)?;
    let data = envelope.get("records").and_then(|rows| rows.get(0)).and_then(|row| row.get("data")).cloned().ok_or_else(|| mlua::Error::runtime("fighter dataset record"))?;
    let input = lua.create_table()?;
    input.set("authored", super::super::json::decode(lua, authored_value.clone(), "authored", 0)?)?;
    input.set("dataset", super::super::json::decode(lua, data.clone(), "dataset", 0)?)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!(r#"local input = ...
        local exports = (function()
{source}
        end)()
        if type(exports) ~= 'table' or type(exports.Compile) ~= 'function' then error('invalid fighter exports') end
        return exports.Compile(input)
    "#);
    let result = table(policy::run_closed(lua, &wrapper, config, (input,), None)?, "result")?;
    let version = result.get::<String>("version")?;
    let stages = table(result.get("stage_seconds")?, "stage_seconds")?;
    let stage_seconds = [integer(&stages, "load")?, integer(&stages, "unload")?, integer(&stages, "launch")?, integer(&stages, "landing")?];
    if version != authored_value.get("version").and_then(|v| v.as_str()).unwrap_or_default() || stage_seconds != [1, 1, 1, 1] {
        return Err(mlua::Error::runtime("fighter policy result does not match the authored policy"));
    }
    let mut definitions = BTreeMap::<i64, Table>::new();
    let abilities = table(result.get("abilities")?, "abilities")?;
    for pair in abilities.pairs::<Value, Value>() {
        let (_, row) = pair?;
        let row = table(row, "ability")?;
        let ability_id = positive(&row, "key")?;
        if definitions.insert(ability_id, table(row.get("data")?, "ability data")?).is_some() {
            return Err(mlua::Error::runtime("duplicate fighter ability definition"));
        }
    }
    for (ability_id, data) in &definitions {
        let mode = data.get::<String>("targetMode")?;
        if !TARGET_MODES.contains(&mode.as_str()) { return Err(mlua::Error::runtime(format!("fighter ability {ability_id} targetMode"))); }
        positive(data, "displayNameID")?;
        positive(data, "iconID")?;
        boolean(data, "disallowInHighSec")?;
        boolean(data, "disallowInLowSec")?;
        optional_integer(data, "tooltipTextID")?;
        optional_integer(data, "turretGraphicID")?;
        optional_boolean(data, "allowInForceField")?;
    }
    let mut carrier = Vec::new();
    let mut counts = CLASSES.map(|name| (name.to_owned(), 0u64)).into_iter().collect::<BTreeMap<_, _>>();
    let types = table(result.get("types")?, "types")?;
    let mut seen = BTreeSet::new();
    for pair in types.pairs::<Value, Value>() {
        let (_, row) = pair?;
        let row = table(row, "type")?;
        let type_id = i32::try_from(positive(&row, "key")?).map_err(mlua::Error::external)?;
        if !seen.insert(type_id) { return Err(mlua::Error::runtime("duplicate fighter type")); }
        let class = row.get::<String>("class")?;
        if !CLASSES.contains(&class.as_str()) {
            return Err(mlua::Error::runtime("fighter type class is not one of the six original classes"));
        }
        let group = integer(&row, "group")?;
        if let Some(sde) = sde {
            let group_id = sde.types.get(type_id).and_then(|ty| ty.group_id).ok_or_else(|| mlua::Error::runtime("fighter type is not in the SDE"))?;
            if i64::from(group_id) != group || class_name(group_id).is_none() {
                return Err(mlua::Error::runtime("fighter type group does not match its class"));
            }
        }
        if class_name(i32::try_from(group).map_err(mlua::Error::external)?) != Some(class.as_str()) {
            return Err(mlua::Error::runtime("fighter type class does not match its group"));
        }
        if let Some(count) = counts.get_mut(&class) { *count += 1; }
        if !CARRIER_CLASSES.contains(&class.as_str()) { continue; }
        let data = table(row.get("data")?, "data")?;
        let declared = data.clone().pairs::<String, Value>().map(|pair| Ok(pair?.0)).collect::<mlua::Result<Vec<_>>>()?;
        if declared.iter().any(|name| !SLOTS.contains(&name.as_str())) { return Err(mlua::Error::runtime("fighter type declares an unknown slot")); }
        let slots = slots(&definitions, &data, sde, type_id)?;
        carrier.push(FighterType { type_id, class_name: class, slots });
    }
    let classes = table(result.get("classes")?, "classes")?;
    for (name, expected) in &counts {
        if classes.get::<u64>(name.as_str())? != *expected {
            return Err(mlua::Error::runtime("fighter class counts do not match the mapped types"));
        }
    }
    let mut unused_ability_ids = Vec::new();
    let unused = table(result.get("unused_ability_ids")?, "unused")?;
    for pair in unused.pairs::<Value, Value>() {
        let (_, value) = pair?;
        let Value::Integer(id) = value else { return Err(mlua::Error::runtime("unused fighter ability id must be an integer")); };
        unused_ability_ids.push(id);
    }
    let shield_only = approved(&result, &authored_value, "shield_only", true)?;
    let subhit_spill = approved(&result, &authored_value, "subhit_spill", false)?;
    let independent_turret_rolls = approved(&result, &authored_value, "independent_turret_rolls", true)?;
    let aoe_applications = integer(&result, "aoe_applications")?;
    if aoe_applications != 1 { return Err(mlua::Error::runtime("fighter policy aoe_applications is not the approved one")); }
    Ok(Definitions {
        version, stage_seconds, shield_only, subhit_spill, independent_turret_rolls, aoe_applications,
        carrier, class_counts: counts.into_iter().collect(), unused_ability_ids, messages: texts,
        tube_repairs_survivors_only: approved(&result, &authored_value, "tube_repairs_survivors_only", true)?,
        tube_replenishes_charges_only: approved(&result, &authored_value, "tube_replenishes_charges_only", true)?,
        space_rearm: approved(&result, &authored_value, "space_rearm", false)?,
        service_cost: approved(&result, &authored_value, "service_cost", false)?,
        cooldown_from_first_success: approved(&result, &authored_value, "cooldown_from_first_success", true)?,
        retain_cooldown_across_unload: approved(&result, &authored_value, "retain_cooldown_across_unload", true)?,
        leave_abandons_unlanded: approved(&result, &authored_value, "leave_abandons_unlanded", true)?,
        scoop_after_control_loss_only: approved(&result, &authored_value, "scoop_after_control_loss_only", true)?,
    })
}

pub(super) fn retained_data(authored: &[u8], dataset: &[u8], messages: &[u8], compiled: &Definitions) -> mlua::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Payload<'a> { authored: &'a [u8], dataset: &'a [u8], messages: &'a [u8], compiled: &'a Definitions }
    serde_json::to_vec(&Payload { authored, dataset, messages, compiled }).map_err(mlua::Error::external)
}

pub(super) fn rebuild(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig, sde: Option<&infinity_sde::Sde>) -> mlua::Result<Definitions> {
    let retained: serde_json::Value = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let authored = bytes(retained.get("authored").unwrap_or(&serde_json::Value::Null), "policy")?;
    let dataset = bytes(retained.get("dataset").unwrap_or(&serde_json::Value::Null), "dataset")?;
    let messages = bytes(retained.get("messages").unwrap_or(&serde_json::Value::Null), "messages")?;
    let mut compiled = compile(lua, source, &authored, &dataset, &messages, config, sde)?;
    let mut stored: Definitions = serde_json::from_value(retained.get("compiled").cloned().unwrap_or_default()).map_err(mlua::Error::external)?;
    let matches = if sde.is_some() {
        stored == compiled
    } else {
        // Retained pins validate source-derived fields without reinterpreting
        // the two SDE closures covered by the original package fingerprint.
        let mut stored_carrier = std::mem::take(&mut stored.carrier);
        let mut compiled_carrier = std::mem::take(&mut compiled.carrier);
        let mut matches = stored == compiled && stored_carrier.len() == compiled_carrier.len();
        for (stored_type, compiled_type) in stored_carrier.iter_mut().zip(&mut compiled_carrier) {
            let mut stored_slots = std::mem::take(&mut stored_type.slots);
            let compiled_slots = std::mem::take(&mut compiled_type.slots);
            matches &= *stored_type == *compiled_type && stored_slots.len() == compiled_slots.len();
            for (stored_slot, compiled_slot) in stored_slots.iter_mut().zip(&compiled_slots) {
                let operands = std::mem::take(&mut stored_slot.operand_attribute_ids);
                let skills = std::mem::take(&mut stored_slot.required_skill_ids);
                matches &= *stored_slot == *compiled_slot;
                stored_slot.operand_attribute_ids = operands;
                stored_slot.required_skill_ids = skills;
            }
            stored_type.slots = stored_slots;
            compiled_type.slots = compiled_slots;
        }
        stored.carrier = stored_carrier;
        compiled.carrier = compiled_carrier;
        matches
    };
    if version != format!("{}/{}", compiled.version, sha256_hex(&dataset)) || !matches {
        return Err(mlua::Error::runtime("retained fighter definitions do not match inputs"));
    }
    Ok(if sde.is_some() { compiled } else { stored })
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
