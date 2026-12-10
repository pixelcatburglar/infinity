//! Immutable mercenary activity policy and original encounter layouts.
//! Mirrors sovereignty/mercenaryden/client/activity and objective chain 88.
//! Lua and original JSON compile once; current SDE supplies gate membership,
//! NPC dogma, wrecks and radii. Retail private spawn/loot tables are unavailable:
//! the retained R1 waves and guaranteed boss key are explicit server substitutes.
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};
use infinity_config::lua::LuaConfig;
use infinity_core::{hash::sha256_hex, vector::V3};
use mlua::{Lua, Value};
use serde::{Deserialize, Serialize};
use super::exploration_dungeons as model;

pub(crate) const NAMESPACE: &str = "mercenary_activities";
pub(super) const COMPILER_IDENTITY: &str = "mercenary-activities-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BossLoot {
    pub npc_type: i32,
    pub type_id: i32,
    pub quantity: i64,
    pub chance: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Template {
    pub dungeon_id: i64,
    pub dungeon_name_id: i64,
    pub name_id: i64,
    pub description_id: i64,
    pub boss_loot: BossLoot,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub version: String,
    pub generation_seconds: i64,
    pub capacity: i64,
    pub expiry_seconds: i64,
    pub reward_version: String,
    pub development_impact: i64,
    pub anarchy_impact: i64,
    pub infomorph_bonus: i64,
    pub templates: Vec<Template>,
    #[serde(serialize_with = "serialize_dungeons", deserialize_with = "deserialize_dungeons")]
    pub dungeons: Arc<model::Definitions>,
}
fn serialize_dungeons<S: serde::Serializer>(value: &Arc<model::Definitions>, serializer: S) -> Result<S::Ok, S::Error> {
    value.as_ref().serialize(serializer)
}
fn deserialize_dungeons<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Arc<model::Definitions>, D::Error> {
    model::Definitions::deserialize(deserializer).map(Arc::new)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authored {
    version: String,
    generation_seconds: i64,
    capacity: i64,
    expiry_seconds: i64,
    reward_version: String,
    development_impact: i64,
    anarchy_impact: i64,
    infomorph_bonus: i64,
    entry_type: i32,
    gate_type: i32,
    beacon_type: i32,
    gate_range: f64,
    gate_position: V3,
    beacon_position: V3,
    arrival: V3,
    combat_origin: V3,
    bounds: [V3; 2],
    wave_position: V3,
    member_spacing: f64,
    templates: Vec<AuthoredTemplate>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthoredTemplate {
    dungeon_id: i64,
    name_id: i64,
    dungeon_name_id: i64,
    description_id: i64,
    lobby: i64,
    combat_room: i64,
    npc_corporation: i64,
    waves: Vec<Vec<Roster>>,
    boss_loot: BossLoot,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Roster { type_id: i32, count: i64 }
fn invalid(detail: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(format!("invalid mercenary activity content: {detail}"))
}
fn object(id: i64, type_id: i32, offset: V3, sde: &infinity_sde::Sde) -> mlua::Result<model::Object> {
    let ty = sde.types.get(type_id).ok_or_else(|| invalid(format!("missing object type {type_id}")))?;
    let radius = ty.radius.filter(|radius| radius.is_finite() && *radius > 0.0)
        .ok_or_else(|| invalid(format!("invalid object radius {type_id}")))?;
    Ok(model::Object { id, type_id: Some(type_id), offset, radius,
        role: model::ObjectRole::Scenery, quantity: 1, distribution: None, loot: None, name: None })
}

pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig, sde: &infinity_sde::Sde) -> mlua::Result<Policy> {
    let authored: Authored = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let input = super::super::json::decode(lua, serde_json::from_slice(data).map_err(mlua::Error::external)?, NAMESPACE, 0)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local policy = (function()\n{source}\nend)(); return policy.Compile(input)");
    let Value::Table(result) = super::policy::run_closed(lua, &wrapper, config, (input,), None)? else { return Err(invalid("Compile result")); };
    let integer = |key: &str| -> mlua::Result<i64> {
        match result.get::<Value>(key)? { Value::Integer(value) => Ok(value), _ => Err(invalid(key)) }
    };
    let groups = sde.typelists.allowed_groups(infinity_sde::typelists::MERCENARY_ACTIVITY_SHIPS).map_err(mlua::Error::external)?.to_vec();
    let digest = sha256_hex(data);
    let mut sites = BTreeMap::new();
    let mut templates = Vec::new();
    for template in authored.templates {
        let combat_point = |point: V3| std::array::from_fn(|axis| point[axis] + authored.combat_origin[axis]);
        if template.waves.is_empty() || template.waves.iter().any(Vec::is_empty) { return Err(invalid("empty encounter")); }
        let gate = model::Gate { object: object(2, authored.gate_type, authored.gate_position, sde)?,
            destination: template.combat_room, range: authored.gate_range, allowed_types: Vec::new(), allowed_groups: groups.clone(),
            denied_fitted_types: Vec::new(), allowed_races: Vec::new(), denied_ship_groups: Vec::new(), requires_clear: false };
        let rooms = vec![
            model::Room { id: template.lobby, arrival: authored.arrival, restricted: false, bounds: authored.bounds,
                objects: vec![object(1, authored.entry_type, [0.0; 3], sde)?], gates: vec![gate] },
            model::Room { id: template.combat_room, arrival: combat_point(authored.arrival), restricted: true,
                bounds: authored.bounds.map(combat_point),
                objects: vec![object(3, authored.beacon_type, combat_point(authored.beacon_position), sde)?], gates: Vec::new() },
        ];
        let mut waves = Vec::new();
        for (index, roster) in template.waves.into_iter().enumerate() {
            let mut spawns = Vec::new();
            for ship in roster {
                if ship.count <= 0 { return Err(invalid("nonpositive NPC count")); }
                for _ in 0..ship.count {
                    let mut offset = combat_point(authored.wave_position);
                    offset[1] += spawns.len() as f64 * authored.member_spacing;
                    spawns.push(model::Spawn { offset, type_id: Some(ship.type_id), group_names: Vec::new(), distance: [0.0; 2],
                        vertical: 0.0, configured_distance: false,
                        candidates: vec![model::NpcChoice { type_id: ship.type_id, distance: None, minimum_distance: 0.0 }] });
                }
            }
            waves.push(model::Wave { key: format!("wave-{}", index + 1), room: template.combat_room,
                trigger: if index == 0 { model::Trigger::Room } else { model::Trigger::Cleared },
                prerequisites: if index == 0 { Vec::new() } else { vec![format!("wave-{index}")] },
                delay_seconds: 0, chance: 1.0, placement: None, spawns, container_object: None });
        }
        let site = model::Site { id: template.dungeon_id, provenance: "server-authored mercenary-activities-r1".into(),
            source_digest: digest.clone(), entry: template.lobby, rooms, waves, completion: model::Completion::Encounters,
            loot_groups: Vec::new(), loot_values: vec![1.0], loot_stacks: [1, 1], loot_factor: [1.0, 1.0], loot_quantity_limit: 1,
            notes: vec!["Private spawn tables unavailable; original fixed roster, order and geometry. Ordinary NPC loot plus one guaranteed boss key; no fixed wallet reward.".into()],
            npc_corporation: template.npc_corporation, loot_choices: Vec::new(), special_loot_chance: 0.0,
            container_policy: model::ContainerPolicy::All, container_failures: Vec::new() };
        if sites.insert(site.id, site).is_some() { return Err(invalid("duplicate dungeon")); }
        templates.push(Template { dungeon_id: template.dungeon_id, dungeon_name_id: template.dungeon_name_id,
            name_id: template.name_id, description_id: template.description_id, boss_loot: template.boss_loot });
    }
    templates.sort_by_key(|template| template.dungeon_id);
    let policy = Policy { version: super::string(&result, "version")?, generation_seconds: integer("generation_seconds")?,
        capacity: integer("capacity")?, expiry_seconds: integer("expiry_seconds")?, reward_version: super::string(&result, "reward_version")?,
        development_impact: integer("development_impact")?, anarchy_impact: integer("anarchy_impact")?, infomorph_bonus: integer("infomorph_bonus")?, templates,
        dungeons: Arc::new(model::Definitions { version: version.into(), source_build: 0, runtime_build: 0, source_digest: digest,
            required_ids: sites.keys().copied().collect(), sites, upgrade_layouts_digest: None }) };
    if authored.version != policy.version || authored.generation_seconds != policy.generation_seconds || authored.capacity != policy.capacity
        || authored.expiry_seconds != policy.expiry_seconds || authored.reward_version != policy.reward_version
        || authored.development_impact != policy.development_impact || authored.anarchy_impact != policy.anarchy_impact
        || authored.infomorph_bonus != policy.infomorph_bonus { return Err(invalid("compiled policy differs from authored terms")); }
    validate(&policy, version)?;
    references(&policy, sde)?;
    Ok(policy)
}
fn validate(policy: &Policy, version: &str) -> mlua::Result<()> {
    if version.is_empty() || policy.version != version || policy.dungeons.version != version || policy.reward_version.is_empty()
        || policy.generation_seconds <= 0 || policy.expiry_seconds <= 0 || policy.capacity <= 0 || policy.infomorph_bonus < 0
        || policy.templates.is_empty() || policy.templates.len() != policy.dungeons.sites.len()
        || !policy.templates.windows(2).all(|pair| pair[0].dungeon_id < pair[1].dungeon_id) { return Err(invalid("identity or activity terms")); }
    model::validate(&policy.dungeons, None)?;
    for template in &policy.templates {
        let site = policy.dungeons.sites.get(&template.dungeon_id).ok_or_else(|| invalid("missing template layout"))?;
        let loot = &template.boss_loot;
        if template.name_id <= 0 || template.description_id <= 0 || template.dungeon_name_id <= 0
            || loot.quantity <= 0 || !loot.chance.is_finite() || !(0.0..=1.0).contains(&loot.chance)
            || site.waves.last().is_none_or(|wave| !wave.spawns.iter().any(|spawn| spawn.type_id == Some(loot.npc_type))) {
            return Err(invalid("template or boss loot"));
        }
    }
    Ok(())
}
pub(super) fn references(policy: &Policy, sde: &infinity_sde::Sde) -> mlua::Result<()> {
    let groups = sde.typelists.allowed_groups(infinity_sde::typelists::MERCENARY_ACTIVITY_SHIPS).map_err(mlua::Error::external)?;
    for template in &policy.templates {
        let dungeon = sde.dungeons.get(template.dungeon_id).ok_or_else(|| invalid("missing SDE dungeon"))?;
        if dungeon.name_id != Some(template.dungeon_name_id) { return Err(invalid("dungeon name identity")); }
        for id in [template.name_id, template.description_id, template.dungeon_name_id] {
            if sde.localization.english(id).is_none_or(str::is_empty) || sde.localization.chinese(id).is_none_or(str::is_empty) {
                return Err(invalid(format!("missing activity message {id}")));
            }
        }
        let site = &policy.dungeons.sites[&template.dungeon_id];
        for room in &site.rooms {
            for gate in &room.gates {
                if gate.allowed_groups != groups { return Err(invalid("gate differs from published type list")); }
            }
            for object in room.objects.iter().chain(room.gates.iter().map(|gate| &gate.object)) {
                if object.type_id.is_none_or(|id| sde.types.get(id).is_none()) { return Err(invalid("missing object type")); }
            }
        }
        let loot = sde.types.get(template.boss_loot.type_id).ok_or_else(|| invalid("missing boss loot type"))?;
        if loot.published != Some(true) || loot.volume.is_none_or(|volume| volume <= 0.0) { return Err(invalid("invalid boss loot item")); }
        let mut types = BTreeSet::new();
        for spawn in site.waves.iter().flat_map(|wave| &wave.spawns) {
            for candidate in &spawn.candidates { types.insert(candidate.type_id); }
        }
        for id in types {
            let ty = sde.types.get(id).ok_or_else(|| invalid(format!("missing NPC {id}")))?;
            if ty.category_id != Some(infinity_core::consts::CATEGORY_ENTITY)
                || ty.group_id.and_then(|group| sde.wrecks.get(id, group, ty.race_id.unwrap_or(0))).is_none()
                || ty.attribute(infinity_core::consts::dogma::ATTR_STRUCTURE_HP).is_none_or(|hp| hp <= 0.0) {
                return Err(invalid(format!("noncombat NPC {id}")));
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
    anyhow::ensure!(row.namespace == NAMESPACE, "invalid mercenary activity namespace");
    Ok(rebuild(&row.data, &row.version)?)
}
