//! Concrete placement and durable objects of a compiled dungeon. Draws precede
//! the transaction; containers, loot, finite blueprint-copy state, resources and
//! site facts commit together. Reopening a committed container never redraws loot.
use super::*;
use model::{ObjectRole, distribution};
use infinity_sde::prices::LOOT_MINIMUM_AVERAGE;

#[derive(Clone)]
struct Physical { type_id: i32, position: V3, radius: f32, quantity: i64, role: ObjectRole, name: Option<String>, loot: Vec<(model::LootChoice, i64)> }

fn draw(range: [f64; 2]) -> f64 { range[0] + rand01() * (range[1] - range[0]) }
fn count(range: [i64; 2]) -> i64 { range[0] + (rand01() * (range[1] - range[0]) as f64) as i64 }

fn loot(sde: &Sde, site: &Site, definition: &model::Site, room: i64, object: &model::Object, copy: i64, region: i64) -> Vec<(model::LootChoice, i64)> {
    let value = definition.loot_values[(site.difficulty.max(1) as usize - 1).min(definition.loot_values.len() - 1)];
    let groups = object.loot.as_ref().map_or(&definition.loot_groups, |policy| &policy.groups);
    let choices = object.loot.as_ref().map_or(&definition.loot_choices, |policy| &policy.choices);
    let chance = object.loot.as_ref().map_or(definition.special_loot_chance, |policy| policy.special_chance);
    let mut loot = Vec::new();
    if !groups.is_empty() {
        let count = count(definition.loot_stacks);
        let rows = sde.prices.average_between(LOOT_MINIMUM_AVERAGE, value).collect();
        loot = sites::select_loot(rows, count as usize, |row| sde.types.get(row.type_id).is_some_and(|ty|
            ty.published == Some(true) && ty.group_id.is_some_and(|group| groups.contains(&group))
                && !choices.iter().any(|choice| choice.type_id == ty.type_id)), rand01)
            .into_iter().map(|row| (model::LootChoice { type_id: row.type_id, blueprint: None, regions: Vec::new() },
                ((value / count as f64 / row.average.max(1.0)) * draw(definition.loot_factor))
                    .round().clamp(1.0, definition.loot_quantity_limit as f64) as i64)).collect();
    }
    let eligible = || choices.iter().filter(|choice| choice.regions.is_empty() || choice.regions.contains(&region));
    let count = eligible().count();
    if count != 0 && distribution::object_sample(site.id, room, object.id, copy, "special-chance") < chance {
        let draw = distribution::object_sample(site.id, room, object.id, copy, "special-choice");
        if let Some(choice) = eligible().nth((draw * count as f64) as usize) {
            loot.push((model::LootChoice { type_id: choice.type_id, blueprint: choice.blueprint, regions: Vec::new() }, 1));
        }
    }
    loot
}

fn materialize(sde: &Sde, site: &Site, definition: &model::Site) -> Result<Vec<Physical>, CallError> {
    let info = system_info(sde, site.system)?;
    let mut objects = Vec::new();
    for room in &definition.rooms {
        for object in &room.objects {
            if object.role == ObjectRole::Scenery { continue; }
            if object.role == ObjectRole::Container && site.containers.is_some() { continue; }
            let copies = object.distribution.as_ref().map_or(1, |distribution| count(distribution.copies));
            for copy in 0..copies {
                let (type_id, position, radius, quantity) = if let Some(distribution) = &object.distribution {
                    let selection = distribution.selections.iter().find(|selection|
                        (selection.security[0]..=selection.security[1]).contains(&info.security)
                        && (selection.classes.is_empty() || selection.classes.contains(&info.class))
                        && (selection.difficulty[0]..=selection.difficulty[1]).contains(&site.difficulty))
                        .ok_or_else(|| invalid(format!("definition {} has no matching object selection", definition.id)))?;
                    let type_id = pick(&selection.candidates).ok_or_else(|| invalid("empty compiled object selection"))?;
                    let ty = sde.types.get(type_id).ok_or_else(|| invalid("compiled type disappeared"))?;
                    let position = distribution::position(site.pos, object.offset, distribution.distance, distribution.vertical, 0.0);
                    let unit_volume = ty.volume.unwrap_or(1.0).max(distribution.minimum_unit_volume);
                    let amount = draw(distribution.quantity);
                    let quantity = if distribution.quantity_is_volume { amount / unit_volume } else { amount }.round().max(1.0) as i64;
                    let radius = if object.role == ObjectRole::Resource {
                        (draw(distribution.radius_base) + (quantity as f64 * unit_volume).cbrt() * distribution.radius_volume_scale)
                            .clamp(distribution.radius_limits[0], distribution.radius_limits[1]) as f32
                    } else { ty.radius.unwrap_or(object.radius) as f32 };
                    (type_id, position, radius, quantity)
                } else {
                    (object.type_id.ok_or_else(|| invalid("object has neither type nor distribution"))?,
                        std::array::from_fn(|axis| site.pos[axis] + object.offset[axis]), object.radius as f32, object.quantity)
                };
                objects.push(Physical { type_id, position, radius, quantity, role: object.role, name: object.name.clone(),
                    loot: if object.role == ObjectRole::Container { loot(sde, site, definition, room.id, object, copy, info.region) } else { Vec::new() } });
            }
        }
    }
    Ok(objects)
}

pub(super) fn scenery(site: &Site, definition: &model::Site) -> Result<(Vec<Ball>, Vec<(i64, i64, usize)>), CallError> {
    let mut scenery = Vec::new();
    let mut gates = Vec::new();
    for room in &definition.rooms {
        for object in room.objects.iter().filter(|object| object.role == ObjectRole::Scenery) {
            let id = crate::services::missions::NEXT_NPC_ID.fetch_add(1, Ordering::Relaxed);
            let position = std::array::from_fn(|axis| site.pos[axis] + object.offset[axis]);
            let mut ball = site_ball(id, object.type_id.ok_or_else(|| invalid("scenery type"))?, position, object.radius as f32, None);
            ball.slim.push(("dunObjectID", Value::Int(object.id)));
            scenery.push(ball);
        }
        for (index, gate) in room.gates.iter().enumerate() {
            let object = &gate.object;
            let id = crate::services::missions::NEXT_NPC_ID.fetch_add(1, Ordering::Relaxed);
            let position = std::array::from_fn(|axis| site.pos[axis] + object.offset[axis]);
            let mut ball = site_ball(id, object.type_id.ok_or_else(|| invalid("gate type"))?, position, object.radius as f32, None);
            ball.slim.extend([("dunObjectID", Value::Int(object.id)), ("gateActivationRange", Value::Float(gate.range))]);
            scenery.push(ball);
            gates.push((id, room.id, index));
        }
    }
    Ok((scenery, gates))
}

pub(super) async fn instantiate(db: &Db, world: &Arc<World>, site: &Site, definition: &model::Site) -> Result<(), CallError> {
    let objects = Arc::new(materialize(world.sde(), site, definition)?);
    let has_resources = objects.iter().any(|object| object.role == ObjectRole::Resource);
    // Field initialization and mining use this same pre-existing settlement lock.
    let _settlement = if has_resources { Some(infinity_economy::market::lock().await) } else { None };
    let actor = world.asteroid_actor(site.system).ok_or_else(|| invalid("object actor unavailable"))?;
    let inputs = Arc::new(crate::space::asteroids::GenerationInputs::authored(site.pos,
        objects.iter().filter(|object| object.role == ObjectRole::Resource)
            .map(|object| (object.type_id, object.quantity, object.radius, object.position))));
    let snapshot = site.clone();
    let resources_complete = definition.completion == model::Completion::Resources;
    let (containers, resources, persisted) = db.transaction::<_, _, CallError, Outbox<()>, _, _, _>(
        |tx, _| {
            let (objects, inputs, mut site) = (objects.clone(), inputs.clone(), snapshot.clone());
            Box::pin(async move {
                let mut containers = Vec::new();
                for object in objects.iter().filter(|object| object.role == ObjectRole::Container) {
                    let id = infinity_storage::dao::exploration::insert_container(tx, object.type_id, site.system, object.position).await.map_err(db_err)?;
                    for (choice, quantity) in &object.loot {
                        if let Some(copy) = choice.blueprint {
                            let item = infinity_storage::dao::industry::insert_copy(tx, choice.type_id, 1, id, 0,
                                infinity_core::consts::BLUEPRINT_COPY_QUANTITY).await.map_err(db_err)?;
                            infinity_storage::dao::industry::set_blueprint(tx, item, copy.material_efficiency,
                                copy.time_efficiency, copy.runs).await.map_err(db_err)?;
                        } else {
                            infinity_storage::dao::exploration::insert_loot(tx, choice.type_id, id, *quantity).await.map_err(db_err)?;
                        }
                    }
                    containers.push((id, object.clone()));
                }
                let resources = if has_resources {
                    Some(crate::space::asteroids::prepare_field(tx, site.system, site.id, filetime_now(), &inputs, false).await?)
                } else { None };
                if !containers.is_empty() { site.containers = Some(containers.iter().map(|(id, _)| *id).collect()); }
                if resources_complete { site.containers = Some(resources.as_ref().map_or_else(Vec::new, |resources| resources.ids())); }
                site.in_space = true;
                save_site(tx, &site).await?;
                Ok((containers, resources, site))
            })
        },
        |value, _| async move { Ok(value) },
    ).await?;
    if let Some(current) = state().sites.get_mut(&site.id) {
        current.containers = persisted.containers;
        current.in_space = true;
    }
    let (scenery, gates) = scenery(site, definition)?;
    let mut balls = scenery.clone();
    balls.extend(containers.into_iter().map(|(id, object)| {
        let mut ball = site_ball(id, object.type_id, object.position, object.radius, Some(0));
        if let Some(name) = object.name { ball.slim.push(("name", Value::unicode(name))); }
        ball
    }));
    let (system, site_id) = (site.system, site.id);
    world.with(system, move |actor| { for ball in balls { actor.add_dungeon_object(site_id, ball); } }).await.ok_or_else(|| invalid("object actor disappeared"))?;
    let rock_ids = resources.as_ref().map_or_else(Vec::new, |resources| resources.ids());
    if let Some(resources) = resources {
        if !crate::space::asteroids::publish(world, system, &actor, resources).await { return Err(invalid("resource publication")); }
    }
    if let Some(current) = state().sites.get_mut(&site.id) {
        current.run.scenery = Arc::new(scenery);
        current.run.gates = gates;
        current.run.instantiated = true;
    }
    if resources_complete { track_site_clearance(db.clone(), world.clone(), site.id, system, rock_ids, None); }
    Ok(())
}

/// The materializer persists actual container IDs in retained room/object order.
/// Keyed policies admit only one copy per unique object, so this mapping survives
/// restart without guessing item IDs or adding a second object registry.
pub(super) fn container_object(site: &Site, definition: &model::Site, container: i64) -> Result<Option<i64>, CallError> {
    let Some(ids) = &site.containers else { return Ok(None) };
    let objects = || definition.rooms.iter().flat_map(|room| &room.objects).filter(|object| object.role == ObjectRole::Container);
    if objects().count() != ids.len() || objects().any(|object|
        object.distribution.as_ref().is_some_and(|distribution| distribution.copies != [1, 1])) {
        return Err(invalid("keyed container materialization mismatch"));
    }
    Ok(ids.iter().position(|id| *id == container).and_then(|index| objects().nth(index)).map(|object| object.id))
}

/// Resolve only the version bound to this site, never the active catalogue.
pub(super) fn completion_rule(site:&Site)->Result<infinity_storage::dao::exploration::CompletionRule,CallError> {
    use infinity_storage::dao::exploration::CompletionRule;
    if site.dungeon_id.is_none() {return Ok(CompletionRule::All);}
    let definition=definition(site)?;
    Ok(match &definition.container_policy {
        model::ContainerPolicy::All=>CompletionRule::All,
        model::ContainerPolicy::Any=>CompletionRule::Any,
        model::ContainerPolicy::ObjectKeys {object_ids}=>{
            let mut required=Vec::with_capacity(object_ids.len());
            for &id in site.containers.as_deref().unwrap_or(&[]) {
                if container_object(site,&definition,id)?.is_some_and(|key|object_ids.contains(&key)) {
                    required.push(id);
                }
            }
            if required.len()!=object_ids.len() {return Err(invalid("required container identity mapping"));}
            CompletionRule::Required(required)
        }
    })
}
