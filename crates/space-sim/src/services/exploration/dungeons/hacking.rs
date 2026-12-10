//! Per-can hacking failures, durable terminal claims and real response cohorts.
//! Client hackingMgr loss and close-window actions share this path. Persistent
//! counts and generation receipts live in exploration_sites.failed_hacks; Run
//! holds only the current actor group projection. No NPC cycle polls the DB.
//! General expedition/journal progression is outside this consumer.
use super::*;
use infinity_storage::dao::exploration::hacking as dao;

#[derive(Clone)]
pub(in crate::services::exploration) struct Response {
    pub generation: i64,
    pub group: Option<u64>,
    pub members: Vec<i64>,
    pub closed: bool,
}

fn target(container: i64) -> Result<Option<(Site, model::ContainerFailure)>, CallError> {
    let Some(site) = state().sites.values().find(|site| site.containers.as_ref()
        .is_some_and(|ids| ids.contains(&container))).cloned() else { return Ok(None) };
    if site.dungeon_id.is_none() { return Ok(None); }
    let definition = definition(&site)?;
    if definition.container_failures.is_empty() { return Ok(None); }
    let object = objects::container_object(&site, &definition, container)?;
    Ok(definition.container_failures.iter().find(|policy| Some(policy.object_id) == object)
        .cloned().map(|policy| (site, policy)))
}

/// At a cold boundary load only failure generations, without resetting scene or
/// completion state. Existing in-process cohorts remain owned by NPC sleep.
pub(super) async fn restore(db: &Db, site: &Site) -> Result<(), CallError> {
    let Some(projection) = dao::projection(db, site.id).await.map_err(db_err)? else { return Ok(()) };
    if let Some(current) = state().sites.get_mut(&site.id) {
        for can in projection.hacked {
            if !current.hacked.contains(&can) { current.hacked.push(can); }
        }
        for (can, failure) in projection.failures {
            let closed = failure.destroyed || current.hacked.contains(&can);
            let response = Response { generation: failure.response_generation, closed,
                group: None, members: Vec::new() };
            if closed || (failure.response_generation > 0 && !failure.response_cleared) {
                current.run.responses.entry(can).and_modify(|current| {
                    if !current.closed && (closed || current.generation < response.generation) {
                        *current = response.clone();
                    }
                }).or_insert(response);
            }
        }
    }
    Ok(())
}

/// Called only at player arrival/start or after a newly committed failure.
pub(super) async fn activate(db: &Db, world: &Arc<World>, site_id: i64) -> Result<(), CallError> {
    let pending = {
        let state = state();
        let Some(site) = state.sites.get(&site_id) else { return Ok(()) };
        site.run.responses.iter().filter(|(_, response)| !response.closed && response.group.is_none())
            .map(|(&can, response)| (can, response.generation)).collect::<Vec<_>>()
    };
    for (can, generation) in pending { spawn(db, world, can, generation).await?; }
    Ok(())
}

async fn spawn(db: &Db, world: &Arc<World>, can: i64, generation: i64) -> Result<(), CallError> {
    let Some((site, policy)) = target(can)? else { return Ok(()) };
    let Some(key) = &policy.response_wave else { return Ok(()) };
    let definition = definition(&site)?;
    let wave = definition.waves.iter().find(|wave| &wave.key == key
        && wave.trigger == model::Trigger::ContainerFailed && wave.container_object == Some(policy.object_id))
        .ok_or_else(|| invalid("missing container response wave"))?;
    // Reserve this projection before awaiting NPC creation. The durable generation
    // remains pending if spawning fails; a later arrival/start can restore it.
    {
        let mut state = state();
        let Some(current) = state.sites.get_mut(&site.id) else { return Ok(()) };
        let Some(response) = current.run.responses.get_mut(&can) else { return Ok(()) };
        if response.closed || response.generation != generation || response.group.is_some() { return Ok(()) }
        response.group = Some(0);
    }
    let members = match waves::spawn_members(db, world, site.id, site.system, site.pos, &definition, wave).await {
        Ok(members) => members,
        Err(error) => {
            if let Some(current) = state().sites.get_mut(&site.id) {
                if let Some(response) = current.run.responses.get_mut(&can) {
                    if !response.closed && response.generation == generation { response.group = None; }
                }
            }
            return Err(error);
        }
    };
    let (site_id, system) = (site.id, site.system);
    let db = db.clone();
    let weak = Arc::downgrade(world);
    world.with(system, move |actor| {
        let mut state = state();
        let Some(current) = state.sites.get_mut(&site_id).filter(|current|
            current.run.responses.get(&can).is_some_and(|response|
                !response.closed && response.generation == generation && response.group == Some(0))) else {
            for id in members { actor.remove_ball(id); }
            return;
        };
        let group = actor.spawn_group(members.iter().copied(), move |actor| actor.defer(async move {
            let Some(world) = weak.upgrade() else { return };
            if let Err(error) = cleared(&db, &world, site_id, can, generation).await {
                warn!(site_id, can, "container response completion: {}", err_text(error));
            }
        }));
        current.npcs.get_or_insert_with(Vec::new).extend(members.iter().copied());
        current.run.responses.insert(can, Response { generation, group: Some(group), members, closed: false });
        drop(state);
        if actor.group_remaining(group) > 0 && !actor.mark_npc_group_sleepable(group,
            crate::space::system::npc_sleep::NpcSpawnOrigin::Exploration(site_id)) {
            warn!(site_id, can, group, "container response refused NPC sleep marking");
        }
    }).await.ok_or_else(|| invalid("response actor disappeared"))?;
    Ok(())
}

async fn cleared(db: &Db, _world: &Arc<World>, site: i64, can: i64, generation: i64) -> Result<(), CallError> {
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        dao::defeated(tx, site, can, generation).await.map_err(db_err)
    }), |accepted, ()| async move {
        if accepted {
            if let Some(current) = state().sites.get_mut(&site) {
                if current.run.responses.get(&can).is_some_and(|r| !r.closed && r.generation == generation) {
                    current.run.responses.remove(&can);
                }
            }
        }
        Ok(())
    }).await
}

/// The game owns this monotonic identity; a second terminal cannot claim it.
/// Session/fit/range validation has already happened at hacking::start.
pub(in crate::services) async fn begin(db: &Db, world: &Arc<World>, container: i64, character: i64) -> Result<i64, CallError> {
    let Some((site, policy)) = target(container)? else { return Ok(0) };
    restore(db, &site).await?;
    activate(db, world, site.id).await?;
    let response = state().sites.get(&site.id).and_then(|s| s.run.responses.get(&container)).cloned();
    if policy.block_while_response_alive {
        if let Some(response) = response {
            if response.closed { return Err(notify_error(messages::HACK_CONTAINER_ALREADY_HACKED)); }
            let alive = match response.group {
                Some(0) | None => true,
                Some(group) => world.with(site.system, move |actor| actor.group_remaining(group) != 0).await.unwrap_or(true),
            };
            if alive { return Err(notify_error(messages::exploration::HACK_CONTAINER_DEFENDERS_ALIVE)); }
            cleared(db, world, site.id, container, response.generation).await?;
        }
    }
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        let Some(mut failures) = dao::lock_unhacked(tx, site.id, container).await.map_err(db_err)? else {
            return Err(notify_error(messages::HACK_CONTAINER_ALREADY_HACKED));
        };
        let failure = failures.entry(container).or_default();
        if failure.destroyed { return Err(notify_error(messages::HACK_CONTAINER_ALREADY_HACKED)); }
        failure.attempts += 1;
        failure.pending.insert(character, failure.attempts);
        let token = failure.attempts;
        dao::save(tx, site.id, &failures).await.map_err(db_err)?;
        Ok(token)
    }), |token, ()| async move { Ok(token) }).await
}

pub(in crate::services) async fn failed(db: &Db, world: &Arc<World>, container: i64, character: i64, token: i64) -> Result<bool, CallError> {
    let Some((site, policy)) = target(container)? else { return Ok(true) };
    let site_id = site.id;
    let result = db.transaction(|tx, _: &mut ()| {
        let policy = policy.clone();
        Box::pin(async move {
            let Some(mut failures) = dao::lock_unhacked(tx, site_id, container).await.map_err(db_err)? else { return Ok(None) };
            let Some(failure) = failures.get_mut(&container) else { return Ok(None) };
            if failure.destroyed { return Ok(None) }
            if failure.pending.get(&character) != Some(&token) {
                return Ok((failure.accepted_attempt == token && failure.character == character).then(||failure.clone()));
            }
            failure.pending.remove(&character);
            failure.character = character;
            failure.accepted_attempt = token;
            failure.failures += 1;
            failure.destroyed = policy.destroy_after.is_some_and(|limit| failure.failures >= limit);
            if !failure.destroyed && policy.response_wave.is_some()
                && (failure.response_generation == 0 || failure.response_cleared) {
                failure.response_generation += 1;
                failure.response_cleared = false;
            }
            let accepted = failure.clone();
            if failure.destroyed { infinity_storage::dao::exploration::delete_container(tx, container).await.map_err(db_err)?; }
            dao::save(tx, site_id, &failures).await.map_err(db_err)?;
            Ok::<_, CallError>(Some(accepted))
        })
    }, |result, ()| async move { Ok(result) }).await?;
    let Some(failure) = result else { return Ok(false) };
    {
        if failure.destroyed {
            let response = state().sites.get_mut(&site_id).and_then(|site| site.run.responses.insert(container,
                Response { generation: failure.response_generation, group: None, members: Vec::new(), closed: true }));
            if policy.clear_response_on_destroy {
                if let Some(response) = response { for id in response.members { world.remove_ball(site.system, id).await; } }
            }
            world.remove_ball(site.system, container).await;
        }
    }
    restore(db, &site).await?;
    activate(db, world, site_id).await?;
    exhausted(db, world, site_id).await?;
    Ok(!state().sites.get(&site_id).is_some_and(|site|site.hacked.contains(&container)))
}

/// Failed cans are terminal, never successful. Preserve the original ordered
/// slots and use the one existing retirement path only after every can resolves.
pub(super) async fn exhausted(db: &Db, world: &Arc<World>, site_id: i64) -> Result<(), CallError> {
    let Some(site) = state().sites.get(&site_id).cloned() else { return Ok(()) };
    if site.run.replacing { return Ok(()) }
    let Some(cans) = &site.containers else { return Ok(()) };
    if cans.is_empty() { return Ok(()) }
    let Some(failures) = dao::load(db, site_id, false).await.map_err(db_err)? else { return Ok(()) };
    if !cans.iter().all(|can| site.hacked.contains(can) || failures.get(can).is_some_and(|failure|failure.destroyed)) {
        return Ok(());
    }
    if !super::super::upgrades::exhausted(db, world, site_id).await? {
        super::retire_after_linger(db, world, site_id, true);
    }
    Ok(())
}

#[cfg(all(test, feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-services"))]
mod tests;
