//! Immutable exploration layouts and encounter policy compiled at content publication.
//! The client consumes dungeon rooms through `parklife/dungeonTracking.py` and
//! `keeper.ActivateAccelerationGate`. Deployed layouts are supplemented at startup
//! by original upgrade-family layouts resolved against real SDE metadata/types.
//! Both use the existing room, NPC, resource, hacking and retained-package engine;
//! private geometry and reward weights are substitutes, not retail captures.

use std::collections::{BTreeMap, BTreeSet};
use mlua::{Lua, Value};
use serde::{Deserialize, Serialize};
use infinity_config::lua::LuaConfig;
use infinity_core::vector::V3;
pub(crate) mod distribution;
mod upgrades;
mod containers;

pub(crate) const NAMESPACE: &str = "exploration_dungeons";
pub(super) const COMPILER_IDENTITY: &str = "exploration-dungeons-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definitions {
    pub version: String,
    pub source_build: i64,
    pub runtime_build: i64,
    pub source_digest: String,
    pub required_ids: BTreeSet<i64>,
    pub sites: BTreeMap<i64, Site>,
    /// A retained package must never regenerate its layouts against a newer SDE.
    #[serde(default)]
    pub(super) upgrade_layouts_digest: Option<String>,
}

impl Definitions {
    /// Include original authoring identity when publishing an extended layout set.
    /// Retained packages already carry their final version and are never republished.
    pub(super) fn package_version(&self) -> String {
        match &self.upgrade_layouts_digest {
            Some(digest) => format!("{}/upgrade-layouts-{digest}", self.version),
            None => self.version.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Site {
    pub id: i64,
    pub provenance: String,
    pub source_digest: String,
    pub entry: i64,
    pub rooms: Vec<Room>,
    pub waves: Vec<Wave>,
    pub completion: Completion,
    pub loot_groups: Vec<i32>,
    pub loot_values: Vec<f64>,
    pub loot_stacks: [i64; 2],
    pub loot_factor: [f64; 2],
    pub loot_quantity_limit: i64,
    pub notes: Vec<String>,
    pub npc_corporation: i64,
    /// Exact special rewards resolved once from authored public type names.
    #[serde(default)]
    pub loot_choices: Vec<LootChoice>,
    #[serde(default)]
    pub special_loot_chance: f64,
    #[serde(default)]
    pub container_policy: ContainerPolicy,
    #[serde(default)]
    pub container_failures: Vec<ContainerFailure>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LootChoice {
    pub type_id: i32,
    pub blueprint: Option<BlueprintCopy>,
    #[serde(default)]
    pub regions: Vec<i64>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BlueprintCopy {
    pub runs: i32,
    pub material_efficiency: i32,
    pub time_efficiency: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContainerLoot {
    pub groups: Vec<i32>,
    pub choices: Vec<LootChoice>,
    pub special_chance: f64,
}

/// Success predicates over actual retained object keys; old packages remain All.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ContainerPolicy {
    #[default]
    All,
    Any,
    ObjectKeys { object_ids: Vec<i64> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContainerFailure {
    pub object_id: i64,
    pub destroy_after: Option<i64>,
    pub response_wave: Option<String>,
    pub clear_response_on_destroy: bool,
    pub block_while_response_alive: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Completion { Encounters, Containers, Resources }

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Room {
    pub id: i64,
    pub arrival: V3,
    pub restricted: bool,
    pub bounds: [V3; 2],
    pub objects: Vec<Object>,
    pub gates: Vec<Gate>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Object {
    pub id: i64,
    pub type_id: Option<i32>,
    pub offset: V3,
    pub radius: f64,
    pub role: ObjectRole,
    pub quantity: i64,
    pub distribution: Option<distribution::Distribution>,
    #[serde(default)]
    pub loot: Option<ContainerLoot>,
    #[serde(default)]
    pub name: Option<String>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ObjectRole { Scenery, Container, Resource }
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Gate {
    pub object: Object,
    pub destination: i64,
    pub range: f64,
    pub allowed_types: Vec<i32>,
    /// Empty retains unrestricted legacy packages; populated from static type lists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_groups: Vec<i32>,
    pub denied_fitted_types: Vec<i32>,
    pub allowed_races: Vec<i32>,
    pub denied_ship_groups: Vec<i32>,
    pub requires_clear: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Wave {
    pub key: String,
    pub room: i64,
    pub trigger: Trigger,
    pub prerequisites: Vec<String>,
    pub delay_seconds: u64,
    pub chance: f64,
    pub placement: Option<distribution::EncounterPlacement>,
    pub spawns: Vec<Spawn>,
    #[serde(default)]
    pub container_object: Option<i64>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trigger { Room, Cleared, BattleshipsDestroyed, ContainerHacked, ContainerFailed, Countdown }
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Spawn {
    pub offset: V3,
    pub type_id: Option<i32>,
    pub group_names: Vec<String>,
    pub distance: [f64; 2],
    pub vertical: f64,
    pub configured_distance: bool,
    /// The frozen, startup-resolved selector result is part of retained data.
    #[serde(default)]
    pub candidates: Vec<NpcChoice>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NpcChoice {
    pub type_id: i32,
    pub distance: Option<[f64; 2]>,
    pub minimum_distance: f64,
}

impl Site {
    pub(crate) fn room(&self, id: i64) -> Option<&Room> { self.rooms.iter().find(|room| room.id == id) }
}

fn invalid(detail: impl std::fmt::Display) -> mlua::Error { mlua::Error::runtime(format!("invalid exploration content: {detail}")) }
fn point(point: &V3) -> bool { point.iter().all(|value| value.is_finite()) }

pub(super) fn validate(definitions: &Definitions, sde: Option<&infinity_sde::Sde>) -> mlua::Result<()> {
    if definitions.version.is_empty() || definitions.source_digest.len() != 64
        || definitions.required_ids.iter().any(|id| !definitions.sites.contains_key(id)) {
        return Err(invalid("identity or required definition coverage"));
    }
    if let Some(sde) = sde {
        crate::services::exploration::dungeons::validate_coverage(sde, definitions)
            .map_err(|error| invalid(format!("{error:?}")))?;
    }
    for (&id, site) in &definitions.sites {
        if id != site.id || site.provenance.is_empty() || site.source_digest.len() != 64
            || site.room(site.entry).is_none() || site.loot_values.is_empty()
            || site.loot_values.iter().any(|value| !value.is_finite() || *value <= 0.0)
            || site.loot_stacks[0] <= 0 || site.loot_stacks[1] < site.loot_stacks[0]
            || site.loot_quantity_limit <= 0 || site.loot_factor.iter().any(|value| !value.is_finite() || *value <= 0.0)
            || site.loot_factor[0] > site.loot_factor[1] || site.npc_corporation <= 0 {
            return Err(invalid(format!("definition {id}")));
        }
        containers::validate(site, sde)?;
        let mut rooms = BTreeSet::new();
        for room in &site.rooms {
            if !rooms.insert(room.id) || !point(&room.arrival) || !room.bounds.iter().all(point)
                || (0..3).any(|axis| room.bounds[0][axis] > room.bounds[1][axis]) {
                return Err(invalid(format!("definition {id} room {}", room.id)));
            }
            let mut objects = BTreeSet::new();
            for object in room.objects.iter().chain(room.gates.iter().map(|gate| &gate.object)) {
                if !objects.insert(object.id) || !point(&object.offset) || !object.radius.is_finite()
                    || object.radius <= 0.0 || (object.role == ObjectRole::Resource && object.quantity <= 0 && object.distribution.is_none())
                    || object.distribution.as_ref().is_some_and(|distribution| !distribution.validate())
                    || (object.type_id.is_some() == object.distribution.is_some())
                    || (object.role == ObjectRole::Scenery && object.distribution.is_some()) {
                    return Err(invalid(format!("definition {id} object {}", object.id)));
                }
                if let Some(sde) = sde {
                    let types = object.type_id.iter().copied().chain(object.distribution.iter().flat_map(|distribution|
                        distribution.selections.iter().flat_map(|selection| selection.candidates.iter().copied())));
                    for type_id in types {
                    let ty = sde.types.get(type_id).ok_or_else(|| invalid(format!("definition {id} missing type {type_id}")))?;
                    if object.role == ObjectRole::Resource
                        && ty.category_id != Some(infinity_core::consts::CATEGORY_ASTEROID)
                        && ty.group_id != Some(infinity_core::consts::GROUP_HARVESTABLE_CLOUD) {
                        return Err(invalid(format!("definition {id} non-resource type {type_id}")));
                    }
                    }
                }
            }
            for gate in &room.gates {
                if site.room(gate.destination).is_none() || !gate.range.is_finite() || gate.range <= 0.0 {
                    return Err(invalid(format!("definition {id} gate destination")));
                }
                if let Some(sde) = sde {
                    if gate.allowed_types.iter().chain(&gate.denied_fitted_types).any(|type_id| sde.types.get(*type_id).is_none()) {
                        return Err(invalid(format!("definition {id} gate type restriction")));
                    }
                }
            }
        }
        let mut waves = BTreeSet::new();
        for wave in &site.waves {
            if !waves.insert(&wave.key) || site.room(wave.room).is_none() || wave.spawns.is_empty()
                || !wave.chance.is_finite() || !(0.0..=1.0).contains(&wave.chance)
                || wave.delay_seconds > i64::MAX as u64 / 1000
                || wave.placement.as_ref().is_some_and(|placement| !placement.validate())
                || wave.prerequisites.iter().any(|key| !site.waves.iter().any(|candidate| &candidate.key == key)) {
                return Err(invalid(format!("definition {id} wave {}", wave.key)));
            }
            for spawn in &wave.spawns {
                if !point(&spawn.offset) || spawn.candidates.is_empty()
                    || spawn.distance.iter().any(|value| !value.is_finite() || *value < 0.0)
                    || spawn.candidates.iter().any(|choice| !choice.minimum_distance.is_finite() || choice.minimum_distance < 0.0
                        || choice.distance.is_some_and(|range| range.iter().any(|value| !value.is_finite()) || range[1] < range[0]))
                    || spawn.distance[1] < spawn.distance[0] || !spawn.vertical.is_finite() {
                    return Err(invalid(format!("definition {id} empty NPC selector in {}", wave.key)));
                }
                if let Some(sde) = sde {
                    if spawn.candidates.iter().any(|choice| sde.types.get(choice.type_id).is_none_or(|ty| ty.category_id != Some(infinity_core::consts::CATEGORY_ENTITY))) {
                        return Err(invalid(format!("definition {id} incompatible NPC selector")));
                    }
                }
            }
        }
        let mut degree: BTreeMap<&str, usize> = site.waves.iter().map(|wave| (wave.key.as_str(), wave.prerequisites.len())).collect();
        let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for wave in &site.waves {
            for key in &wave.prerequisites { dependents.entry(key).or_default().push(&wave.key); }
        }
        let mut ready: Vec<_> = degree.iter().filter_map(|(key, count)| (*count == 0).then_some(*key)).collect();
        let mut visited = 0;
        while let Some(key) = ready.pop() {
            visited += 1;
            for dependent in dependents.get(key).into_iter().flatten() {
                let count = degree.get_mut(dependent).expect("validated wave key");
                *count -= 1;
                if *count == 0 { ready.push(*dependent); }
            }
        }
        if visited != site.waves.len() { return Err(invalid(format!("definition {id} cyclic waves"))); }
    }
    Ok(())
}

pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig,
    sde: Option<&infinity_sde::Sde>) -> mlua::Result<Definitions> {
    let mut definitions: Definitions = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    if definitions.version != version { return Err(invalid("version mismatch")); }
    if let Some(sde) = sde { upgrades::materialize(lua, &mut definitions, sde, config)?; }
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!(r#"local input = ...
        local exports = (function() {source} end)()
        if type(exports) ~= 'table' or type(exports.Compile) ~= 'function' then error('invalid exploration exports') end
        for key in pairs(exports) do if key ~= 'Compile' then error('unknown exploration export') end end
        return exports.Compile(input)
    "#);
    let mut npc_groups: BTreeMap<&str, Vec<i32>> = BTreeMap::new();
    if let Some(sde) = sde {
        for ty in sde.types.iter().filter(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_ENTITY)) {
            if let Some(name) = ty.group_id.and_then(|id| sde.types.group(id)).and_then(|group| group.name.as_deref()) {
                npc_groups.entry(name).or_default().push(ty.type_id);
            }
        }
    }
    for site in definitions.sites.values_mut() {
        let input = lua.create_table()?;
        input.set("completion", match site.completion { Completion::Encounters => "encounters", Completion::Containers => "containers", Completion::Resources => "resources" })?;
        input.set("provenance", site.provenance.as_str())?;
        let Value::String(compiled) = super::policy::run_closed(lua, &wrapper, config, (input,), None)? else { return Err(invalid("Compile result")); };
        let expected = match site.completion { Completion::Encounters => "encounters", Completion::Containers => "containers", Completion::Resources => "resources" };
        if compiled.to_str()?.as_ref() != expected { return Err(invalid("Compile changed completion contract")); }
        if let Some(sde) = sde {
            for wave in &mut site.waves {
                if wave.placement.as_ref().is_some_and(|placement| !placement.validate()) {
                    return Err(invalid(format!("definition {} invalid encounter geometry", site.id)));
                }
                for spawn in &mut wave.spawns {
                    if spawn.configured_distance {
                        spawn.distance = infinity_config::game().npc.site_spawn_range_m.map(|value| value as f64);
                        spawn.configured_distance = false;
                    }
                    if !spawn.candidates.is_empty() { continue; }
                    spawn.candidates = if let Some(type_id) = spawn.type_id { vec![NpcChoice { type_id, distance: None, minimum_distance: 0.0 }] } else {
                        spawn.group_names.iter().flat_map(|name| npc_groups.get(name.as_str()).into_iter().flatten())
                            .map(|type_id| NpcChoice { type_id: *type_id, distance: None, minimum_distance: 0.0 }).collect()
                    };
                    spawn.candidates.sort_unstable_by_key(|choice| choice.type_id);
                    spawn.candidates.dedup_by_key(|choice| choice.type_id);
                }
            }
            for room in &mut site.rooms {
                for object in &mut room.objects {
                    if let Some(distribution) = &mut object.distribution {
                        distribution.configure();
                        for selection in &mut distribution.selections { distribution::resolve(selection, sde)?; }
                    }
                }
                let room_id = room.id;
                let objects = room.objects.iter().chain(room.gates.iter().map(|gate| &gate.object)).map(|object| -> (V3, V3) {
                    let (distance, vertical, radius) = object.distribution.as_ref()
                        .map(|distribution| (distribution.distance[1], distribution.vertical, distribution.radius_limits[1].max(object.radius)))
                        .unwrap_or((0.0, 0.0, object.radius));
                    let reach = [distance + radius, distance * vertical.abs() + radius, distance + radius];
                    (std::array::from_fn(|axis| object.offset[axis] - reach[axis]),
                        std::array::from_fn(|axis| object.offset[axis] + reach[axis]))
                });
                let spawns = site.waves.iter().filter(|wave| wave.room == room_id).flat_map(|wave|
                    wave.spawns.iter().map(move |spawn| (wave, spawn))).map(|(wave, spawn)| -> (V3, V3) {
                    let radius = spawn.candidates.iter().filter_map(|choice| sde.types.get(choice.type_id))
                        .map(|ty| ty.radius.unwrap_or(50.0)).fold(0.0_f64, f64::max);
                    let distance = spawn.candidates.iter().map(|choice| choice.distance.unwrap_or(spawn.distance)[1].max(choice.minimum_distance))
                        .fold(0.0_f64, f64::max);
                    let centre = wave.placement.as_ref().map(|placement| placement.bounds()).unwrap_or([[0.0; 3]; 2]);
                    let reach = [distance + radius, distance * spawn.vertical.abs() + radius, distance + radius];
                    (std::array::from_fn(|axis| spawn.offset[axis] + centre[0][axis] - reach[axis]),
                        std::array::from_fn(|axis| spawn.offset[axis] + centre[1][axis] + reach[axis]))
                });
                for (minimum, maximum) in objects.chain(spawns) {
                    for axis in 0..3 {
                        room.bounds[0][axis] = room.bounds[0][axis].min(minimum[axis]);
                        room.bounds[1][axis] = room.bounds[1][axis].max(maximum[axis]);
                    }
                }
            }
        }
    }
    validate(&definitions, sde)?;
    Ok(definitions)
}

/// Retain resolved NPC selectors, not the outcome of future SDE reinterpretation.
pub(super) fn retained_data(definitions: &Definitions) -> mlua::Result<Vec<u8>> {
    serde_json::to_vec(definitions).map_err(mlua::Error::external)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
