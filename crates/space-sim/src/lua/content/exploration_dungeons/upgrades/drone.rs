//! Original three-role drone data authoring over actual compatible SDE types.
//! Public detected-site success/failure rules are not private geometry substitutes.
//! Region/race references are public policy; exact copies are retained as assets.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    pub normal_prefix: String,
    pub escalations: Vec<String>,
    container_names: [String; 3], label_keys: [String; 3],
    component_group: String, integrated_prefix: String, blueprint_suffix: String,
    normal_blueprint_runs: i32, normal_blueprint_chance: f64, derelict_blueprint_chance: f64,
    pub destroy_after: i64,
    races: Vec<Race>, filaments: Vec<String>, augmented_runs: BTreeMap<String, i32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Race { regions: BTreeMap<String, i64>, drones: Vec<String> }

fn copies(sde: &Sde, policy: &Policy, original: BlueprintCopy) -> mlua::Result<Vec<LootChoice>> {
    let mut choices = Vec::new();
    for race in &policy.races {
        for (name, &id) in &race.regions {
            if sde.map.region(id).is_none() { return Err(invalid(format!("missing public region {name} ({id})"))); }
        }
        for drone in &race.drones {
            let name = format!("{}{drone}{}", policy.integrated_prefix, policy.blueprint_suffix);
            let ty = named_type(sde, &name)?;
            choices.push(LootChoice { type_id: ty.type_id,
                blueprint: Some(BlueprintCopy { runs: policy.normal_blueprint_runs, ..original }),
                regions: race.regions.values().copied().collect() });
        }
    }
    Ok(choices)
}

pub(super) fn layout(site: &mut Site, derelict: bool, policy: &super::Policy, shared: &Shared,
    sde: &Sde, messages: &BTreeMap<String, String>) -> mlua::Result<()> {
    let drone = &policy.drone;
    let component_group = sde.types.iter().filter_map(|ty| ty.group_id).find(|id|
        sde.types.group(*id).and_then(|group| group.name.as_deref()) == Some(drone.component_group.as_str()))
        .ok_or_else(|| invalid(format!("missing drone loot group {}", drone.component_group)))?;
    let choices = if derelict {
        drone.augmented_runs.iter().map(|(name, &runs)| Ok(LootChoice { type_id: named_type(sde, name)?.type_id,
            blueprint: Some(BlueprintCopy { runs, ..policy.blueprint_copy }), regions: Vec::new() })).collect::<mlua::Result<Vec<_>>>()?
    } else { copies(sde, drone, policy.blueprint_copy)? };
    site.completion = Completion::Containers;
    site.container_policy = if derelict { ContainerPolicy::All } else { ContainerPolicy::ObjectKeys { object_ids: vec![1] } };
    site.rooms[0].objects.clear();
    site.waves.clear();
    site.container_failures.clear();
    site.loot_groups.clear();
    for (index, name) in drone.container_names.iter().enumerate() {
        let id = index as i64 + 1;
        let ty = named_type(sde, name)?;
        if crate::services::hacking::required_analyzer_skill(ty).map_err(|error| invalid(format!("{error:?}")))?
            != Some(shared.container_skills["data"]) { return Err(invalid(format!("non-data drone container {name}"))); }
        let mut distribution = policy.container_distribution.clone();
        distribution.copies = [1, 1];
        let mut selected = selection();
        selected.type_names.push(name.clone());
        distribution.selections.push(selected);
        let mut container = object(id, ObjectRole::Container, distribution, shared.container_radius);
        container.name = Some(messages.get(&drone.label_keys[index]).ok_or_else(|| invalid("missing drone role label"))?.clone());
        let mut loot = ContainerLoot { groups: if derelict || index > 0 { vec![component_group] } else { Vec::new() },
            choices: choices.clone(), special_chance: if derelict { drone.derelict_blueprint_chance } else { drone.normal_blueprint_chance } };
        if !derelict && index == 0 {
            for name in &drone.filaments { loot.choices.push(LootChoice { type_id: named_type(sde, name)?.type_id, blueprint: None, regions: Vec::new() }); }
        }
        container.loot = Some(loot);
        site.rooms[0].objects.push(container);
        let wave = format!("failed-object-{id}");
        site.container_failures.push(ContainerFailure { object_id: id, destroy_after: if derelict { None } else { Some(drone.destroy_after) },
            response_wave: Some(wave.clone()), clear_response_on_destroy: !derelict, block_while_response_alive: true });
        site.waves.push(Wave { key: wave, room: site.entry, trigger: Trigger::ContainerFailed, prerequisites: Vec::new(),
            delay_seconds: 0, chance: 1.0, placement: None, container_object: Some(id),
            spawns: vec![Spawn { offset: [0.0; 3], type_id: None,
                group_names: vec![format!("{} {}", shared.npc_default_prefix, shared.npc_classes[0][0])],
                distance: policy.npc_distance, vertical: policy.npc_vertical, configured_distance: false, candidates: Vec::new() }] });
    }
    Ok(())
}
