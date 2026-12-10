//! Publication exercises real compiler/type resolution with shared synthetic SDE.
use super::*;
use infinity_sde::{dungeons::{Dungeon, Dungeons}, localization::{LocalizedText, Localization}, rows::{types::*, dogma}, types::Types};
use infinity_core::consts::{CATEGORY_ASTEROID, CATEGORY_ENTITY, CATEGORY_BLUEPRINT, SKILL_HACKING, SKILL_ARCHAEOLOGY, dogma::ATTR_REQUIRED_SKILLS};

const SOURCE: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/exploration_dungeons/policy.lua"));
const POLICY: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/exploration_dungeons/upgrade_layouts.json"));

fn ty(id: i32, name: &str, category: i32, group: i32) -> TypeRow {
    TypeRow { type_id: id, group_id: Some(group), category_id: Some(category), name: Some(name.into()),
        lower_name: Some(name.to_lowercase()), mass: None, capacity: None, volume: Some(1.0), radius: Some(50.0),
        portion_size: Some(1), base_price: None, published: Some(true), market_group_id: None, race_id: None, icon_id: None,
        ship_class: None, meta_level: None, }
}

fn fixture() -> infinity_sde::Sde {
    let mut sde = infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT);
    let policy: serde_json::Value = serde_json::from_slice(POLICY).unwrap();
    let shared: serde_json::Value = serde_json::from_slice(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/exploration_dungeons/existing_server.json"))).unwrap();
    let mut types = Vec::new();
    let mut groups = Vec::new();
    let mut attrs = Vec::new();
    let mut metadata = Vec::new();
    let mut names = Vec::new();
    let mut add_dungeon = |name: String, archetype: i64, faction| {
        let id = metadata.len() as i64 + 1;
        metadata.push(Dungeon { id, name_id: Some(id), has_name: true, difficulty: Some(2),
            faction_id: faction, archetype: Some(archetype), gated: false });
        names.push(LocalizedText { id, text: Some(name) });
    };
    for (faction, prefix) in shared["npc_prefixes"].as_object().unwrap().iter()
        .map(|(id, name)| (id.parse::<i64>().unwrap(), name.as_str().unwrap()))
        .chain(std::iter::once((500021, "Asteroid Rogue Drone"))) {
        for class in ["Frigate", "Destroyer", "Cruiser", "BattleCruiser", "Battleship"] {
            let group_id = groups.len() as i32 + 1;
            let name = format!("{prefix} {class}");
            groups.push(GroupRow { group_id, category_id: Some(CATEGORY_ENTITY), name: Some(name.clone()), lower_name: None });
            types.push(ty(types.len() as i32 + 1, &name, CATEGORY_ENTITY, group_id));
        }
        let prefix = shared["container_prefixes"][faction.to_string()].as_str().unwrap_or("Drone");
        add_dungeon(format!("{prefix} Hub"), 24, Some(faction));
    }
    for modifier in ["Hidden", "Forsaken", "Forlorn"] {
        for subtype in ["Den", "Rally Point", "Hub"] {
            add_dungeon(format!("Blood Raider {modifier} {subtype}"), 24, Some(500012));
        }
    }
    // Every public mineral gets its own type and all three deposit sizes.
    for ore in policy["ore_names"].as_array().unwrap() {
        let ore = ore.as_str().unwrap();
        let id = types.len() as i32 + 1;
        types.push(ty(id, ore, CATEGORY_ASTEROID, id));
        for size in ["Small ", "", "Large "] { add_dungeon(format!("{size}{ore} Deposit"), 27, None); }
    }
    for (name, ores) in policy["escalation_ore_groups"].as_object().unwrap() {
        add_dungeon(name.clone(), 31, Some(500021));
        for ore in ores.as_array().unwrap() {
            let ore = ore.as_str().unwrap();
            let id = types.len() as i32 + 1;
            types.push(ty(id, ore, CATEGORY_ASTEROID, id));
            groups.push(GroupRow { group_id: id, category_id: Some(CATEGORY_ASTEROID), name: Some(ore.into()), lower_name: None });
        }
    }
    for (family, skill, archetype, normal, escalation) in [
        ("data", SKILL_HACKING, 45, "Detected Central Guristas Survey Site", "Detected Central Guristas Archive Hub"),
        ("relic", SKILL_ARCHAEOLOGY, 44, "Detected Ruined Guristas Temple Site", "Detected Ruined Guristas Colonial Remnants"),
    ] {
        add_dungeon(normal.into(), archetype, Some(500010));
        add_dungeon(escalation.into(), archetype, Some(500010));
        let id = types.len() as i32 + 1;
        types.push(ty(id, &format!("Guristas {family}"), 6, 1207));
        attrs.extend([AttributeRow { type_id: id, attribute_id: ATTR_REQUIRED_SKILLS[0], value: f64::from(skill) },
            AttributeRow { type_id: id, attribute_id: 1, value: 1.0 }]);
        for name in policy["escalation_container_names"][family].as_array().unwrap() {
            let id = types.len() as i32 + 1;
            types.push(ty(id, name.as_str().unwrap(), 6, 306));
        }
        for name in policy["escalation_loot_names"][family].as_array().unwrap() {
            if types.iter().any(|ty| ty.name.as_deref() == name.as_str()) { continue; }
            let id = types.len() as i32 + 1;
            types.push(ty(id, name.as_str().unwrap(), if name.as_str().unwrap().ends_with(" Blueprint") { CATEGORY_BLUEPRINT } else { 4 }, id));
        }
    }
    let drone = &policy["drone"];
    add_dungeon(format!("{}DG003", drone["normal_prefix"].as_str().unwrap()), 45, Some(500021));
    add_dungeon("Detected Ruined Rogue Drone Temple Site".into(), 44, Some(500021));
    for name in drone["escalations"].as_array().unwrap() { add_dungeon(name.as_str().unwrap().into(), 31, Some(500021)); }
    for name in drone["container_names"].as_array().unwrap().iter().map(|name| name.as_str().unwrap())
        .chain(std::iter::once("Small Rogue Drone Debris")) {
        let id = types.len() as i32 + 1;
        types.push(ty(id, name, 6, 1207));
        attrs.extend([AttributeRow { type_id: id, attribute_id: ATTR_REQUIRED_SKILLS[0],
            value: f64::from(if name.contains("Debris") { SKILL_ARCHAEOLOGY } else { SKILL_HACKING }) },
            AttributeRow { type_id: id, attribute_id: 1, value: 1.0 }]);
    }
    let mut regions = Vec::new();
    for race in drone["races"].as_array().unwrap() {
        regions.extend(race["regions"].as_object().unwrap().values().map(|id| infinity_sde::map::Region {
            region_id: id.as_i64().unwrap(), wormhole_class_id: None, nebula_id: None,
        }));
        for name in race["drones"].as_array().unwrap() {
            let name = format!("{}{}{}", drone["integrated_prefix"].as_str().unwrap(), name.as_str().unwrap(), drone["blueprint_suffix"].as_str().unwrap());
            let id = types.len() as i32 + 1;
            types.push(ty(id, &name, CATEGORY_BLUEPRINT, id));
        }
    }
    for name in drone["augmented_runs"].as_object().unwrap().keys().map(String::as_str)
        .chain(drone["filaments"].as_array().unwrap().iter().map(|name| name.as_str().unwrap())) {
        let id = types.len() as i32 + 1;
        types.push(ty(id, name, if name.ends_with(" Blueprint") { CATEGORY_BLUEPRINT } else { 4 }, id));
    }
    let group = types.len() as i32 + 1;
    groups.push(GroupRow { group_id: group, category_id: Some(4), name: Some(drone["component_group"].as_str().unwrap().into()), lower_name: None });
    types.push(ty(group, "Synthetic drone component", 4, group));
    sde.map = infinity_sde::map::Map::from_rows(vec![], regions, vec![], vec![], vec![], vec![], vec![], vec![]).unwrap();
    attrs.sort_unstable_by_key(|row| (row.type_id, row.attribute_id));
    sde.types = Types::from_rows(types, groups, vec![], attrs, vec![], vec![]);
    sde.dogma = infinity_sde::dogma::Dogma::from_rows(vec![dogma::AttributeRow {
        attribute_id: 1, name: Some("hackable".into()), default_value: None, stackable: None, high_is_good: None,
    }], vec![], vec![]);
    sde.dungeons = Dungeons::from_rows(metadata);
    sde.localization = Localization::from_rows(names, vec![]);
    sde
}

fn authored() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"version":"synthetic", "source_build":1,"runtime_build":1,
        "source_digest":"0".repeat(64),"required_ids":[],"sites":{}})).unwrap()
}

#[test]
fn upgrade_families_compile_to_real_encounters_specific_ore_and_seven_hackable_containers() {
    let sde = fixture();
    let definitions = compile(&Lua::new(), SOURCE, &authored(), "synthetic", &LuaConfig::default(), Some(&sde)).unwrap();
    assert_eq!(definitions.sites.len(), sde.dungeons.iter().count());
    for dungeon in sde.dungeons.iter() {
        let name = sde.localization.english(dungeon.name_id.unwrap()).unwrap();
        let site = &definitions.sites[&dungeon.id];
        match site.completion {
            Completion::Encounters => {
                assert!(!site.waves.is_empty());
                assert!(site.waves.iter().flat_map(|wave| &wave.spawns).all(|spawn| !spawn.candidates.is_empty()));
                assert_eq!(site.waves.last().unwrap().prerequisites.len(), 1);
                if let Some(suffix) = name.strip_prefix("Blood Raider ") {
                    let (subtype, extra) = [("Hidden ", 1), ("Forsaken ", 2), ("Forlorn ", 3)].into_iter()
                        .find_map(|(prefix, extra)| suffix.strip_prefix(prefix).map(|subtype| (subtype, extra))).unwrap();
                    let base_waves = match subtype { "Den" | "Rally Point" => 3, "Hub" => 4, _ => unreachable!() };
                    assert_eq!(site.waves.len(), base_waves + extra, "{name}");
                    assert!(site.waves.iter().all(|wave| wave.spawns.len() == 5), "{name}");
                    assert!(site.waves.iter().flat_map(|wave| &wave.spawns).flat_map(|spawn| &spawn.candidates)
                        .all(|choice| sde.types.get(choice.type_id).unwrap().name.as_deref()
                            .is_some_and(|name| name.starts_with("Asteroid Blood Raiders "))), "{name}");
                }
            }
            Completion::Resources => {
                assert!(site.rooms[0].objects.iter().all(|object| object.role == ObjectRole::Resource));
                if let Some(ore) = name.strip_suffix(" Deposit").map(|name| name.strip_prefix("Small ").or_else(|| name.strip_prefix("Large ")).unwrap_or(name)) {
                    let candidates = &site.rooms[0].objects[0].distribution.as_ref().unwrap().selections[0].candidates;
                    assert!(candidates.iter().all(|id| sde.types.get(*id).unwrap().name.as_deref() == Some(ore)));
                }
            }
            Completion::Containers => {
                assert!(site.waves.iter().all(|wave| wave.trigger == Trigger::ContainerFailed));
                let containers = &site.rooms[0].objects;
                assert!(containers.iter().all(|object| !object.distribution.as_ref().unwrap().selections[0].candidates.is_empty()));
                if !site.loot_choices.is_empty() {
                    assert_eq!(site.special_loot_chance, 0.1);
                    assert_eq!(site.loot_choices.len(), if dungeon.archetype == Some(45) { 16 } else { 4 });
                    assert_eq!(containers.iter().map(|object| object.distribution.as_ref().unwrap().copies[0]).sum::<i64>(), 7);
                    for choice in &site.loot_choices {
                        if let Some(copy) = choice.blueprint { assert_eq!((copy.runs, copy.material_efficiency, copy.time_efficiency), (1, 0, 0)); }
                    }
                }
                if name.starts_with("Detected Abandoned") {
                    assert_eq!(site.container_policy, ContainerPolicy::ObjectKeys { object_ids: vec![1] });
                    assert_eq!(containers.len(), 3);
                    assert!(site.container_failures.iter().all(|failure| failure.destroy_after == Some(2) && failure.clear_response_on_destroy));
                    assert!(containers[0].loot.as_ref().unwrap().groups.is_empty());
                } else if name.starts_with("Derelict ") {
                    assert_eq!(site.container_policy, ContainerPolicy::All);
                    assert_eq!(containers.len(), 3);
                    assert!(site.container_failures.iter().all(|failure| failure.destroy_after.is_none()));
                    for choice in &containers[0].loot.as_ref().unwrap().choices {
                        let name = sde.types.get(choice.type_id).unwrap().name.as_ref().unwrap();
                        let expected = serde_json::from_slice::<serde_json::Value>(POLICY).unwrap()["drone"]["augmented_runs"][name].as_i64().unwrap();
                        assert_eq!(i64::from(choice.blueprint.unwrap().runs), expected);
                    }
                } else if name.contains("Ruined ") && !name.ends_with("Colonial Remnants") {
                    assert_eq!(site.container_policy, ContainerPolicy::Any);
                }
            }
        }
    }
    let retained = retained_data(&definitions).unwrap();
    let rebuilt = compile(&Lua::new(), SOURCE, &retained, "synthetic", &LuaConfig::default(), Some(&sde)).unwrap();
    assert_eq!(retained, retained_data(&rebuilt).unwrap());
}

#[test]
fn missing_promised_mineral_refuses_publication_instead_of_substituting_generic_ore() {
    let mut sde = fixture();
    sde.types = Types::from_rows(vec![ty(1, "Veldspar", CATEGORY_ASTEROID, 1)], vec![], vec![], vec![], vec![], vec![]);
    sde.dungeons = Dungeons::from_rows(vec![Dungeon { id: 1, name_id: Some(1), has_name: true,
        difficulty: Some(2), faction_id: None, archetype: Some(27), gated: false }]);
    sde.localization = Localization::from_rows(vec![LocalizedText { id: 1, text: Some("Small Mordunium Deposit".into()) }], vec![]);
    assert!(compile(&Lua::new(), SOURCE, &authored(), "synthetic", &LuaConfig::default(), Some(&sde)).is_err());
}
