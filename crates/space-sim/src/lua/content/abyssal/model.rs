//! Frozen ordinary Abyss content and sampled plans.
//! Mirrors `abyss/game_mode.py` and the NPC spawn diagnostic consumer.
//! Authored policy is joined to startup SDE; no runtime SQL or Lua is supported.
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use infinity_core::vector::V3;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definitions {
    pub version: String,
    pub admission: AdmissionPolicy,
    pub provenance: String,
    pub modes: Vec<Mode>,
    pub budgets: Vec<i64>,
    pub room_extra: Vec<i64>,
    pub stages: Vec<Vec<i64>>,
    pub families: Vec<Family>,
    pub layouts: Vec<Layout>,
    pub geometry: Geometry,
    pub loot: LootPolicy,
    pub environment: EnvironmentPolicy,
    pub boundary: BoundaryPolicy,
    pub max_roots: i64,
    pub max_controllers: i64,
    pub support_divisor: i64,
    pub child_type: i32,
    pub children_by_tier: Vec<i64>,
    pub child_offsets: Vec<V3>,
    pub archetype: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Mode { pub id: i64, pub hull_list: i32, pub max_pilots: i64, pub keys: i64 }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Family { pub id: i64, pub name: String, pub minimum_tier: i64, pub leaders: Vec<Candidate>, pub pool: Vec<Candidate> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Candidate { pub type_id: i32, pub cost: i64, pub minimum_tier: i64, pub support: bool, pub controller: bool, pub weight: i64, pub behavior: String, pub tags: Vec<String> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AdmissionPolicy { pub run_duration_seconds: i64, pub trace_lifetime_seconds: i64, pub deployment_exclusion_list: i64, pub deployment_exclusion_range: f64, pub gate_range: f64, pub maximum_tier_by_deca_security: BTreeMap<i64,i64>, pub unrestricted_tier: i64, pub filament_group: i32, pub entrance_type: i32,
    /// Server scene hold: Jump.py JumpOutAbyssal.StartEffect sleeps 6000 ms before starting its tunnel.
    /// This adopts that client lead-in, not a recovered private server transfer duration.
    pub transition_delay_ms: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Layout { pub id: i64, pub rotation_degrees: f64, pub npc_radius: f64 }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Geometry { pub arrival: V3, pub exit: V3, pub cache: V3, pub extraction: Vec<V3>, pub environment: Vec<V3>, pub npc_center: V3, pub npc_z: Vec<f64> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct LootPolicy { pub guaranteed: Vec<GuaranteedLoot>, pub filament_chance: Vec<i64>, pub blueprint_chance: Vec<i64>, pub blueprint_pools: Vec<Vec<i32>>, pub mutaplasmid_chance: Vec<i64>, pub mutaplasmids: Vec<i32>, pub extraction_divisor: i64, pub filament_tier_attribute: i32, pub filament_weather_attribute: i32 }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct GuaranteedLoot { pub type_id: i32, pub quantities: Vec<i64>, pub extraction: bool }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct EnvironmentPolicy { pub weather_ids: Vec<i64>, pub weather_types: Vec<Vec<i32>>, pub cloud_types: Vec<Vec<i32>>, pub pylons: Vec<Option<i32>>, pub suppressors: Vec<Option<i32>>, pub size_by_tier: Vec<usize>, pub internal_gate: i32, pub final_gate: i32, pub cache_by_mode: Vec<i32>, pub extraction_type: i32 }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BoundaryPolicy { pub safe_radius: f64, pub warning_radius: f64, pub lethal_radius: f64, pub warning_damage: [f64;4], pub outer_damage: [f64;4] }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct TypeProjection { pub type_id: i32, pub name: String, pub radius: f64, pub initial_shield: Option<f64>, pub initial_armor_damage: Option<f64>, pub initial_hull_damage: Option<f64>, pub attributes: Vec<(i32,f64)>, pub effects: Vec<i32> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CompiledAbyssContent { pub definitions: Definitions, pub types: BTreeMap<i32,TypeProjection>, pub filaments: Vec<Filament>, pub hulls: BTreeMap<i64,Vec<i32>>, pub admission_cells: i64, pub room_slots: i64 }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Filament { pub tier: i64, pub weather: i64, pub type_id: i32 }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct RunPlan { pub version: String, pub seed: u64, pub mode_id: i64, pub tier: i64, pub weather: i64, pub weather_stage: i64, pub rooms: Vec<RoomPlan> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct RoomPlan { pub ordinal: i64, pub layout_id: i64, pub arrival: V3, pub exit: V3, pub family_id: i64, pub budget: i64, pub spent: i64, pub remaining: i64, pub npcs: Vec<NpcPlan>, pub objects: Vec<ObjectPlan> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct NpcPlan { pub type_id: i32, pub position: V3, pub required: bool, pub controller_slot: Option<i64>, pub cost: i64, pub behavior: String, pub tags: Vec<String>, pub weight: i64 }
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
pub(crate) enum ObjectKind { Weather, Cloud, Pylon, Suppressor, Gate, Cache, Extraction }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ObjectPlan { pub kind: ObjectKind, pub type_id: i32, pub position: V3, pub loot: Vec<LootPlan> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct LootPlan { pub type_id: i32, pub quantity: i64, pub blueprint: Option<BlueprintCopy> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BlueprintCopy { pub runs: i64, pub material_efficiency: i64, pub time_efficiency: i64 }
