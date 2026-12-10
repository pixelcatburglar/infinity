//! Persistent activity instances use the existing exploration site, room, gate
//! and NPC group engine. The activity UUID is the external dungeon identity.
//! Runtime facts live in game.dungeon_instances and its waves/members; static
//! content comes from the retained mercenary activity package. No offline combat
//! is simulated. Only a committed natural NPC loss can advance required waves.
use super::*;
use infinity_storage::dao::dungeon_instances as dao;
pub(crate) use dao::Instance;
use crate::services::mercenary_dens::activities::Uuid;

pub(crate) fn position(sde: &Sde, system: i64) -> V3 {
    super::super::generation::exploration_site_position(sde, system)
}

pub(crate) async fn create_in(tx: &(impl Executor + ?Sized), activity: Uuid, owner: i64,
    system: i64, template: i64, version: &str, expires_at: i64, position: V3) -> Result<Instance, CallError> {
    let policy = crate::lua::retained_mercenary_activities(version)?;
    let definition = policy.dungeons.sites.get(&template).ok_or_else(|| invalid("activity dungeon definition"))?;
    let site_id = infinity_storage::dao::exploration::next_site_id(tx).await.map_err(db_err)?;
    let instance = Instance { activity_id: infinity_content::uuid_text::format(&activity), site_id, owner_id: owner, system_id: system,
        template_id: template, content_version: version.to_owned(), expires_at, entered_at: None,
        terminal: None, generation: 0, active_rooms: Vec::new() };
    let mut site = super::super::generation::new_site(site_id, system, position, Kind::Anomaly, STRENGTH_ALL, 1.0, &mut HashSet::new());
    site.target = instance.activity_id.clone();
    site.dungeon_id = Some(template);
    site.name_id = policy.templates.iter().find(|t| t.dungeon_id == template).map(|t| t.name_id);
    site.content_version = Some(version.to_owned());
    // Activity dungeons are not randomly generated sensor anomalies. Their
    // physical beacon becomes public only after the first actual entry.
    save_site(tx, &site).await?;
    dao::insert(tx, &instance).await.map_err(db_err)?;
    for wave in &definition.waves {
        dao::insert_wave(tx, site_id, &wave.key, wave.room).await.map_err(db_err)?;
        let centre = wave.placement.as_ref().map(|p| p.offset(site_id, &wave.key)).unwrap_or([0.0; 3]);
        for spawn in &wave.spawns {
            let choice = pick(&spawn.candidates).ok_or_else(|| invalid("empty activity NPC selector"))?;
            let offset = std::array::from_fn(|axis| spawn.offset[axis] + centre[axis]);
            let pos = model::distribution::position(position, offset, choice.distance.unwrap_or(spawn.distance), spawn.vertical, choice.minimum_distance);
            let npc_id = infinity_storage::dao::exploration::next_site_id(tx).await.map_err(db_err)?;
            dao::insert_member(tx, &dao::Member { npc_id, site_id, wave_key: wave.key.clone(), type_id: choice.type_id,
                pos, health: [1.0; 3], dead: false }).await.map_err(db_err)?;
        }
    }
    Ok(instance)
}

pub(crate) async fn publish(db: &Db, world: &Arc<World>, instance: Instance) -> Result<(), CallError> {
    let row = infinity_storage::dao::exploration::lock_site(db, instance.site_id).await.map_err(db_err)?
        .ok_or_else(|| invalid("activity site missing"))?;
    let mut site = site_from_row(row);
    restore(db, &mut site, instance).await?;
    let snapshot = site.clone();
    state().sites.entry(site.id).or_insert(site);
    install_regions(world, &snapshot).await
}

pub(in crate::services::exploration) async fn restore(db: &Db, site: &mut Site, instance: Instance) -> Result<(), CallError> {
    let members = dao::members(db, site.id).await.map_err(db_err)?;
    let waves = dao::waves(db, site.id).await.map_err(db_err)?;
    site.run.active_rooms = instance.active_rooms.iter().copied().collect();
    site.run.cleared = waves.iter().filter(|w| w.cleared).map(|w| w.key.clone()).collect();
    // Cold installation reattaches only persisted unfinished groups before
    // publication; later arrivals must never activate them a second time.
    site.run.started = waves.iter().filter(|wave| wave.started).map(|wave| wave.key.clone()).collect();
    site.run.killed = members.iter().filter(|m| m.dead).map(|m| m.npc_id).collect();
    site.run.members = members;
    site.run.instance = Some(instance);
    Ok(())
}

pub(crate) async fn expire_in(tx: &(impl Executor + ?Sized), activity: Uuid, at: i64) -> Result<Option<Instance>, CallError> {
    dao::expire(tx, &infinity_content::uuid_text::format(&activity), at).await.map_err(db_err)
}

pub(crate) async fn publish_expired(world: &World, instance: Instance) -> Result<(), CallError> {
    let site = state().sites.remove(&instance.site_id);
    let Some(site) = site else { return Ok(()) };
    let definition = definition(&site)?;
    super::super::scanning::broadcast_sites(world, instance.system_id, &[], std::slice::from_ref(&site)).await;
    let system = instance.system_id;
    world.with(system, move |actor| {
        for character in occupants(actor, &site, &definition) {
            actor.notify_pilot(character, "OnExitingDungeon", vec![Value::Int(definition.id)]);
        }
        for npc in &site.run.members { actor.remove_ball(npc.npc_id); }
        for ball in site.run.scenery.iter() { actor.remove_ball(ball.id); }
        actor.remove_dungeon_regions(site.id);
        // Durable containers and taken/player property are deliberately untouched.
    }).await;
    Ok(())
}

pub(in crate::services::exploration) fn active(site: &Site) -> bool {
    site.run.instance.as_ref().is_none_or(|i| i.terminal.is_none() && i.expires_at > filetime_now())
}

pub(super) async fn enter(db: &Db, world: &World, site_id: i64, room: i64) -> Result<bool, CallError> {
    let instance = state().sites.get(&site_id).and_then(|s| s.run.instance.clone());
    let Some(instance) = instance else { return Ok(true) };
    let at = filetime_now();
    if !dao::enter(db, site_id, room, at).await.map_err(db_err)? { return Ok(false); }
    let first = instance.entered_at.is_none();
    let site = {
        let mut state = state();
        let site = state.sites.get_mut(&site_id).ok_or_else(|| invalid("entered activity disappeared"))?;
        if let Some(instance) = &mut site.run.instance {
            instance.entered_at.get_or_insert(at);
            if !instance.active_rooms.contains(&room) { instance.active_rooms.push(room); }
        }
        site.clone()
    };
    if first { super::super::scanning::broadcast_sites(world, site.system, &[site], &[]).await; }
    Ok(true)
}


/// Captured once with the existing periodic/final space snapshot, not per hit.
pub(crate) fn checkpoint(actor: &crate::space::System) -> Vec<dao::Member> {
    let state = state();
    state.sites.values().filter(|s| s.system == actor.system_id() && s.run.instance.is_some())
        .flat_map(|site| site.run.members.iter()).filter_map(|member| {
            if member.dead { return None; }
            let ball = actor.sampled_ball(member.npc_id)?;
            let mut row = member.clone(); row.pos = ball.pos; row.health = ball.health;
            Some(row)
        }).collect()
}

/// The native identifier's default new-style class reduction, shared by all
/// arrivals and the warp boundary. UUID.int is a positive Python long.
pub(crate) fn identifier(id: Uuid) -> Value {
    fn object(class: &str, fields: Vec<(Value, Value)>) -> Value {
        Value::NewObj { data: Box::new(Value::tuple([
            Value::tuple([Value::Global(class.into())]), Value::Dict(fields),
        ])), list: Vec::new(), dict: Vec::new() }
    }
    let mut integer = id.into_iter().rev().collect::<Vec<_>>();
    while integer.len() > 1 && integer.last() == Some(&0) { integer.pop(); }
    if integer.last().is_some_and(|b| b & 0x80 != 0) { integer.push(0); }
    let uuid = object("uuid.UUID", vec![(Value::str("int"), Value::BigLong(integer))]);
    object("evedungeons.common.instance_identifier.DungeonInstanceIdentifier", vec![
        (Value::str("_mode"), Value::str("_MODE_EXTERNAL_ACTIVITY")), (Value::str("_value"), uuid),
    ])
}

pub(crate) fn external_id(value: &Value) -> Option<Uuid> {
    fn fields<'a>(value: &'a Value, class: &str) -> Option<&'a Value> {
        let Value::NewObj { data, list, dict } = value else { return None };
        if !list.is_empty() || !dict.is_empty() { return None; }
        let [args, fields] = data.items()? else { return None };
        let [Value::Global(actual)] = args.items()? else { return None };
        (actual == class).then_some(fields)
    }
    let fields = fields(value, "evedungeons.common.instance_identifier.DungeonInstanceIdentifier")?;
    if fields.get("_mode")?.as_text()?.as_ref() != "_MODE_EXTERNAL_ACTIVITY" { return None; }
    let uuid = self::fields_uuid(fields.get("_value")?)?;
    Some(uuid)
}

fn fields_uuid(value: &Value) -> Option<Uuid> {
    let Value::NewObj { data, list, dict } = value else { return None };
    if !list.is_empty() || !dict.is_empty() { return None; }
    let [args, fields] = data.items()? else { return None };
    let [Value::Global(class)] = args.items()? else { return None };
    if class != "uuid.UUID" { return None; }
    let mut id = [0; infinity_core::consts::UUID_LEN];
    match fields.get("int")? {
        Value::Int(value) if *value >= 0 => {
            let bytes = (*value as u64).to_be_bytes();
            let start = id.len() - bytes.len(); id[start..].copy_from_slice(&bytes);
        }
        Value::BigLong(bytes) => {
            if bytes.is_empty() || bytes.last()? & 0x80 != 0 || bytes.len() > id.len() + 1
                || (bytes.len() > id.len() && bytes.last() != Some(&0)) { return None; }
            for (destination, byte) in id.iter_mut().rev().zip(bytes) { *destination = *byte; }
        }
        _ => return None,
    }
    Some(id)
}

pub(in crate::services::exploration) fn identifier_for(site: &Site) -> Value {
    site.run.instance.as_ref().and_then(|instance| infinity_content::uuid_text::parse(&instance.activity_id,
        infinity_content::uuid_text::Case::Lowercase)).map_or(Value::Int(site.id), identifier)
}

pub(in crate::services::exploration) fn values(site: &Site, definition: &Definition) -> Value {
    let current = definition.waves.iter().filter(|wave| site.run.started.contains(&wave.key)).count();
    let primary_targets: std::collections::BTreeSet<_> = site.run.members.iter()
        .filter(|member| site.run.started.contains(&member.wave_key)
            && !site.run.cleared.contains(&member.wave_key)
            && !member.dead && !site.run.killed.contains(&member.npc_id))
        .map(|member| member.type_id).collect();
    Value::dict([
        ("current_wave", Value::Int(current as i64)),
        ("total_waves", Value::Int(definition.waves.len() as i64)),
        ("primary_targets", Value::list(primary_targets.into_iter().map(|kind| Value::Int(i64::from(kind))))),
    ])
}

pub(crate) async fn warp(c: &mut Client, value: &Value) -> CallResult {
    let refused = || notify_error(messages::exploration::GATE_UNAVAILABLE);
    let id = external_id(value).ok_or_else(refused)?;
    let identity = infinity_service::identity::Identity::from_session(&c.session);
    let system = identity.system_id.filter(|_| identity.station_id.is_none()).ok_or_else(refused)?;
    let instance = dao::get(&c.db, &infinity_content::uuid_text::format(&id)).await.map_err(db_err)?
        .filter(|i| i.owner_id == identity.char_id && i.system_id == system && i.terminal.is_none()
            && i.expires_at > filetime_now()).ok_or_else(refused)?;
    if !state().sites.contains_key(&instance.site_id) { publish(&c.db, &c.world, instance.clone()).await?; }
    let site = state().sites.get(&instance.site_id).cloned().ok_or_else(refused)?;
    let definition = definition(&site)?;
    let room = definition.room(definition.entry).ok_or_else(refused)?;
    let point = std::array::from_fn(|axis| site.pos[axis] + room.arrival[axis]);
    let callback = super::super::landing::callback(&c.db, &c.world, c.login.user_id, identity.char_id, site.id, None)?;
    crate::services::ship::warp_destination(&identity, &c.db, &c.world, Some(system), None,
        crate::space::system::warp::WarpDestination::Exact(point), Some(callback), Value::Dict(Vec::new())).await
}

pub(crate) fn owns_npc(npc: i64) -> bool {
    state().sites.values().any(|site| site.run.instance.is_some()
        && site.run.members.iter().any(|member| member.npc_id == npc))
}

pub(crate) fn additional_loot(npc: i64, kind: i32) -> anyhow::Result<Vec<(i32, i64)>> {
    let binding = state().sites.values().find(|site| site.run.instance.is_some()
        && site.run.members.iter().any(|member| member.npc_id == npc))
        .and_then(|site| site.run.instance.clone());
    let Some(instance) = binding else { return Ok(Vec::new()) };
    let pin = crate::lua::retained_content(crate::lua::content::mercenary_activities::NAMESPACE, &instance.content_version)
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let policy = pin.mercenary_activities().ok_or_else(|| anyhow::anyhow!("activity content domain"))?;
    let template = policy.templates.iter().find(|t| t.dungeon_id == instance.template_id)
        .ok_or_else(|| anyhow::anyhow!("activity template missing"))?;
    let loot = &template.boss_loot;
    Ok(if loot.npc_type == kind && rand01() < loot.chance { vec![(loot.type_id, loot.quantity)] } else { Vec::new() })
}

pub(crate) fn activity_for_npc(npc: i64) -> Option<Uuid> {
    let instance = state().sites.values().find(|site| site.run.members.iter().any(|m| m.npc_id == npc))
        .and_then(|site| site.run.instance.clone())?;
    infinity_content::uuid_text::parse(&instance.activity_id, infinity_content::uuid_text::Case::Lowercase)
}

pub(super) async fn publish_values(world: &World, site_id: i64, completed: bool) -> Result<(), CallError> {
    let Some(site) = state().sites.get(&site_id).cloned() else { return Ok(()) };
    if site.run.instance.is_none() { return Ok(()); }
    let definition = definition(&site)?;
    let values = values(&site, &definition);
    if completed {
        super::super::scanning::broadcast_sites(world, site.system, &[], std::slice::from_ref(&site)).await;
    }
    world.with(site.system, move |actor| {
        let pilots = occupants(actor, &site, &definition);
        for character in pilots {
            actor.notify_pilot(character, "OnDungeonValues", vec![Value::Int(definition.id), values.clone()]);
            if completed { actor.notify_pilot(character, "OnDungeonCompleted", vec![Value::Int(definition.id)]); }
        }
    }).await;
    if completed {
        if let Some(site) = state().sites.get_mut(&site_id) {
            if let Some(instance) = &mut site.run.instance {
                instance.terminal = Some("completed".into());
                instance.generation += 1;
            }
        }
    }
    Ok(())
}

fn occupants(actor: &crate::space::System, site: &Site, definition: &model::Site) -> Vec<i64> {
    actor.pilots().filter_map(|ball| {
        let position = actor.sample_position(ball.id)?;
        definition.rooms.iter().any(|room| (0..3).all(|axis| position[axis] >= site.pos[axis] + room.bounds[0][axis]
            && position[axis] <= site.pos[axis] + room.bounds[1][axis])).then_some(ball.char_id).flatten()
    }).collect()
}

/// Wrap the existing warp arrival rather than reporting an exit on submission.
pub(crate) async fn departure(world: &World, character: i64, system: i64,
    next: Option<crate::space::system::warp_arrival::ArrivalCallback>) -> Option<crate::space::system::warp_arrival::ArrivalCallback> {
    let position = world.with(system, move |actor| actor.pilot_ball(character)
        .and_then(|ball| actor.sample_position(ball.id))).await.flatten();
    let position = match position { Some(position) => position, None => return next };
    let sites: Vec<_> = state().sites.values().filter(|site| site.system == system && site.run.instance.is_some())
        .filter_map(|site| definition(site).ok().filter(|definition| definition.rooms.iter().any(|room|
            (0..3).all(|axis| position[axis] >= site.pos[axis] + room.bounds[0][axis]
                && position[axis] <= site.pos[axis] + room.bounds[1][axis])))
            .map(|definition| (site.clone(), definition))).collect();
    if sites.is_empty() { return next; }
    Some(Box::new(move |actor| {
        for (site, definition) in sites {
            if !occupants(actor, &site, &definition).contains(&character) {
                actor.notify_pilot(character, "OnExitingDungeon", vec![Value::Int(definition.id)]);
            }
        }
        if let Some(next) = next { next(actor); }
    }))
}
