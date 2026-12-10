//! Startup authoring projection for upgrade encounters, mineral fields and hacking.
//! Public family names select real SDE dungeons; the existing author policy supplies
//! NPC classes, faction prefixes and ordinary loot. No client layout table is shipped.
//! Generated geometry is original, retained in the exploration package and consumed
//! by the same runtime engine as deployed layouts, with no runtime name matching.
use super::*;
use distribution::{Distribution, Selection, ContainerSelection};
use infinity_sde::{Sde, dungeons::Dungeon};
mod drone;

const POLICY: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/exploration_dungeons/upgrade_layouts.json"));
const SHARED: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/exploration_dungeons/existing_server.json"));
const MESSAGES: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/exploration_dungeons/messages.lua"));
/// Existing provenance contract also accepted by already-deployed Lua policy.
const PROVENANCE: &str = "existing_server_authoring";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    sources: Vec<String>,
    #[serde(deserialize_with = "deserialize_archetypes")]
    archetypes: BTreeMap<String, i64>, drone_container_prefix: String, drone_combat_prefix: String,
    detector_prefix: String, escalation_suffixes: Vec<String>,
    combat_ranks: BTreeMap<String, usize>,
    combat_modifiers: BTreeMap<String, usize>,
    combat_wave_counts: Vec<usize>,
    npc_distance: [f64; 2], npc_vertical: f64,
    ore_names: Vec<String>, deposit_sizes: BTreeMap<String, usize>, deposit_suffix: String,
    ore_copies: Vec<i64>, ore_volume: Vec<f64>,
    resource_distribution: Distribution, container_distribution: Distribution,
    escalation_ore_groups: BTreeMap<String, Vec<String>>,
    escalation_container_copies: Vec<i64>, container_tiers: Vec<f64>,
    escalation_loot_names: BTreeMap<String, Vec<String>>,
    escalation_container_names: BTreeMap<String, Vec<String>>,
    blueprint_copy: BlueprintCopy, special_loot_chance: f64,
    normal_container_count: i64,
    drone: drone::Policy,
}

fn deserialize_archetypes<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, i64>, D::Error> {
    BTreeMap::<String, String>::deserialize(deserializer)?.into_iter()
        .map(|(name, value)| value.parse().map(|id| (name, id)).map_err(serde::de::Error::custom))
        .collect()
}
/// This is a projection of the existing authoring source, not another policy.
#[derive(Deserialize)]
struct Shared {
    npc_classes: Vec<Vec<String>>, npc_prefixes: BTreeMap<i64, String>,
    npc_default_prefix: String, npc_default_corporation: i64,
    container_prefixes: BTreeMap<i64, String>,
    container_group: i32, container_radius: f64, container_skills: BTreeMap<String, i32>,
    loot_values: Vec<f64>, loot_stacks: [i64; 2], loot_factor: [f64; 2],
    loot_quantity_limit: i64, loot_groups: BTreeMap<String, Vec<i32>>,
}

fn selection() -> Selection {
    Selection { security: [f64::MIN, f64::MAX], classes: Vec::new(), difficulty: [i64::MIN, i64::MAX],
        type_names: Vec::new(), group_names: Vec::new(), ore_variants: false, published: false,
        container: None, candidates: Vec::new() }
}

fn object(id: i64, role: ObjectRole, distribution: Distribution, radius: f64) -> Object {
    Object { id, type_id: None, offset: [0.0; 3], radius, role, quantity: 1, distribution: Some(distribution), loot: None, name: None }
}

fn encounters(site: &mut Site, rank: usize, waves: usize, policy: &Policy, shared: &Shared, faction: Option<i64>) {
    let prefix = faction.and_then(|id| shared.npc_prefixes.get(&id)).unwrap_or(&shared.npc_default_prefix);
    let classes = &shared.npc_classes[rank];
    for index in 0..waves {
        let previous = (index > 0).then(|| format!("wave-{}", index - 1));
        site.waves.push(Wave { key: format!("wave-{index}"), room: site.entry,
            trigger: if index == 0 { Trigger::Room } else { Trigger::Cleared },
            prerequisites: previous.into_iter().collect(), delay_seconds: 0, chance: 1.0, placement: None, container_object: None,
            spawns: classes.iter().map(|class| Spawn { offset: [0.0; 3], type_id: None,
                group_names: vec![format!("{prefix} {class}")], distance: policy.npc_distance,
                vertical: policy.npc_vertical, configured_distance: false, candidates: Vec::new() }).collect() });
    }
}

fn resources(site: &mut Site, rank: usize, names: &[String], groups: bool, policy: &Policy) {
    // Separate batches guarantee every authored ore occurs, rather than randomizing
    // a mixed selector and possibly omitting the mineral the upgrade promises.
    for (index, name) in names.iter().enumerate() {
        let mut distribution = policy.resource_distribution.clone();
        distribution.copies = [policy.ore_copies[rank]; 2];
        distribution.quantity = [policy.ore_volume[rank]; 2];
        let mut selected = selection();
        if groups { selected.group_names.push(name.clone()); selected.ore_variants = true; }
        else { selected.type_names.push(name.clone()); }
        distribution.selections.push(selected);
        site.rooms[0].objects.push(object(index as i64 + 1, ObjectRole::Resource, distribution, 1.0));
    }
}

fn containers(site: &mut Site, family: &str, escalation: bool, faction: Option<i64>, policy: &Policy, shared: &Shared) {
    let prefix = faction.and_then(|id| shared.container_prefixes.get(&id)).unwrap_or(&policy.drone_container_prefix);
    let tiers = if escalation { policy.container_tiers.as_slice() } else { &policy.container_tiers[..1] };
    for (index, &maximum_tier) in tiers.iter().enumerate() {
        let mut distribution = policy.container_distribution.clone();
        let mut selected = selection();
        if escalation {
            selected.type_names.push(policy.escalation_container_names[family][index].clone());
        } else {
            selected.container = Some(ContainerSelection { prefix: prefix.clone(), skill: shared.container_skills[family],
                maximum_tier, allow_name_contains: true, group: shared.container_group });
        }
        distribution.selections.push(selected);
        let copies = if escalation { policy.escalation_container_copies[index] } else { policy.normal_container_count };
        distribution.copies = [1, 1];
        for _ in 0..copies {
            let id = site.rooms[0].objects.len() as i64 + 1;
            site.rooms[0].objects.push(object(id, ObjectRole::Container, distribution.clone(), shared.container_radius));
            site.container_failures.push(ContainerFailure { object_id: id, destroy_after: Some(policy.drone.destroy_after),
                response_wave: None, clear_response_on_destroy: false, block_while_response_alive: false });
        }
    }
    site.loot_groups = shared.loot_groups[family].clone();
}

fn combat_rank(name: &str, policy: &Policy, shared: &Shared) -> Option<(usize, usize)> {
    if let Some(rank) = policy.combat_ranks.get(name) { return Some((*rank, 0)); }
    let suffix = shared.container_prefixes.values().map(String::as_str).chain(std::iter::once(policy.drone_combat_prefix.as_str()))
        .find_map(|prefix| name.strip_prefix(prefix).and_then(|suffix| suffix.strip_prefix(' ')))?;
    let (suffix, extra) = policy.combat_modifiers.iter().find_map(|(prefix, extra)|
        suffix.strip_prefix(prefix.as_str()).map(|suffix| (suffix, *extra))).unwrap_or((suffix, 0));
    policy.combat_ranks.get(suffix).map(|rank| (*rank, extra))
}

fn base(id: i64, digest: &str, policy: &Policy, shared: &Shared) -> Site {
    Site { id, provenance: PROVENANCE.into(), source_digest: digest.into(), entry: 1,
        rooms: vec![Room { id: 1, arrival: [0.0; 3], restricted: false,
            bounds: [[0.0; 3]; 2], objects: Vec::new(), gates: Vec::new() }], waves: Vec::new(),
        completion: Completion::Encounters, loot_groups: Vec::new(), loot_choices: Vec::new(), special_loot_chance: 0.0,
        container_policy: ContainerPolicy::All, container_failures: Vec::new(),
        loot_values: shared.loot_values.clone(), loot_stacks: shared.loot_stacks,
        loot_factor: shared.loot_factor, loot_quantity_limit: shared.loot_quantity_limit,
        notes: policy.sources.clone(), npc_corporation: shared.npc_default_corporation }
}

fn layout(dungeon: &Dungeon, name: &str, digest: &str, policy: &Policy, shared: &Shared, sde: &Sde, messages: &BTreeMap<String, String>) -> mlua::Result<Option<Site>> {
    let mut site = base(dungeon.id, digest, policy, shared);
    if let Some(names) = policy.escalation_ore_groups.get(name) {
        site.completion = Completion::Resources;
        resources(&mut site, policy.ore_copies.len() - 1, names, true, policy);
    } else if let Some((ore, rank)) = policy.ore_names.iter().find_map(|ore| policy.deposit_sizes.iter()
        .find_map(|(prefix, rank)| name.strip_prefix(prefix.as_str()).and_then(|value| value.strip_suffix(policy.deposit_suffix.as_str()))
            .is_some_and(|value| value == ore.as_str()).then_some((ore, *rank)))) {
        site.completion = Completion::Resources;
        resources(&mut site, rank, std::slice::from_ref(ore), false, policy);
    } else if policy.drone.escalations.iter().any(|candidate| candidate == name) {
        drone::layout(&mut site, true, policy, shared, sde, messages)?;
    } else if name.starts_with(policy.detector_prefix.as_str()) && [policy.archetypes["relic"], policy.archetypes["data"]]
        .into_iter().any(|archetype| dungeon.archetype == Some(archetype)) {
        let family = if dungeon.archetype == Some(policy.archetypes["data"]) { "data" } else { "relic" };
        let escalation = policy.escalation_suffixes.iter().any(|suffix| name.ends_with(suffix.as_str()));
        site.completion = Completion::Containers;
        containers(&mut site, family, escalation, dungeon.faction_id, policy, shared);
        if family == "relic" && !escalation { site.container_policy = ContainerPolicy::Any; }
        if name.starts_with(policy.drone.normal_prefix.as_str()) {
            drone::layout(&mut site, false, policy, shared, sde, messages)?;
        }
        if escalation {
            site.special_loot_chance = policy.special_loot_chance;
            for name in &policy.escalation_loot_names[family] {
                let ty = named_type(sde, name)?;
                site.loot_choices.push(LootChoice { type_id: ty.type_id,
                    blueprint: (ty.category_id == Some(infinity_core::consts::CATEGORY_BLUEPRINT)).then_some(policy.blueprint_copy), regions: Vec::new() });
            }
        }
    } else if dungeon.archetype == Some(policy.archetypes["combat"]) {
        let Some((rank, extra)) = combat_rank(name, policy, shared) else { return Ok(None) };
        encounters(&mut site, rank, policy.combat_wave_counts[rank] + extra, policy, shared, dungeon.faction_id);
        if let Some(corporation) = dungeon.faction_id.and_then(|id| sde.factions.get(id)).and_then(|faction| faction.corporation_id) {
            site.npc_corporation = corporation;
        }
    } else { return Ok(None); }
    Ok(Some(site))
}

pub(super) fn materialize(lua: &Lua, definitions: &mut Definitions, sde: &Sde, config: &LuaConfig) -> mlua::Result<()> {
    if definitions.upgrade_layouts_digest.is_some() { return Ok(()); }
    let policy: Policy = serde_json::from_slice(POLICY).map_err(mlua::Error::external)?;
    let shared: Shared = serde_json::from_slice(SHARED).map_err(mlua::Error::external)?;
    let digest = infinity_core::hash::sha256_hex_chunks([POLICY, SHARED, MESSAGES]);
    let messages = super::super::messages(lua, MESSAGES, config)?;
    for dungeon in sde.dungeons.iter() {
        let Some(name) = dungeon.name_id.and_then(|id| sde.localization.english(id)) else { continue };
        if let Some(site) = layout(dungeon, name.trim(), &digest, &policy, &shared, sde, &messages)? {
            definitions.required_ids.insert(dungeon.id);
            definitions.sites.insert(dungeon.id, site);
        }
    }
    definitions.upgrade_layouts_digest = Some(digest);
    Ok(())
}

fn named_type<'a>(sde: &'a Sde, name: &str) -> mlua::Result<&'a infinity_sde::types::TypeData> {
    let mut matches = sde.types.iter().filter(|ty| ty.name.as_deref() == Some(name));
    let value = matches.next().ok_or_else(|| invalid(format!("missing authored type {name}")))?;
    if matches.next().is_some() { return Err(invalid(format!("ambiguous authored type {name}"))); }
    Ok(value)
}
