//! One exploration content consumer for geometry, resources, encounters and gates.
//! Runtime state belongs to the existing site lifetime; actor spawn-group callbacks
//! survive NPC sleep and never restart an already-started wave. Immutable definitions
//! resolve by the site's durable content version, not the currently active package.
use super::*;
use crate::lua::content::exploration_dungeons as model;
mod objects;
mod waves;
pub(super) mod gates;
pub(crate) mod cold;

#[derive(Clone, Default)]
pub(super) struct Run {
    pub loading: bool,
    pub instantiated: bool,
    pub active_rooms: HashSet<i64>,
    pub started: HashSet<String>,
    pub cleared: HashSet<String>,
    pub countdowns: HashMap<String, bool>,
    pub scenery: Arc<Vec<Ball>>,
    pub gates: Vec<(i64, i64, usize)>,
    pub replacing: bool,
}

pub(super) struct Definition {
    catalogue: Arc<model::Definitions>,
    id: i64,
}
impl std::ops::Deref for Definition {
    type Target = model::Site;
    fn deref(&self) -> &Self::Target { &self.catalogue.sites[&self.id] }
}

fn invalid(detail: impl std::fmt::Display) -> CallError {
    CallError::Internal(anyhow::anyhow!("exploration content: {detail}"))
}

pub(super) fn bind_new(site: &mut Site) -> Result<(), CallError> {
    let Some(id) = site.dungeon_id else { return Ok(()) };
    let pin = crate::lua::content_policy(model::NAMESPACE)?;
    if !pin.exploration_dungeons().is_some_and(|definitions| definitions.sites.contains_key(&id)) {
        return Err(invalid(format!("definition {id} is not published")));
    }
    site.content_version = Some(pin.version().to_owned());
    Ok(())
}

pub(super) fn definition(site: &Site) -> Result<Definition, CallError> {
    let id = site.dungeon_id.ok_or_else(|| invalid("site has no dungeon"))?;
    let version = site.content_version.as_deref().ok_or_else(|| invalid(format!("site {} has no bound version", site.id)))?;
    let pin = crate::lua::retained_content(model::NAMESPACE, version)?;
    let catalogue = pin.exploration_dungeons().ok_or_else(|| invalid("package domain"))?.clone();
    if !catalogue.sites.contains_key(&id) { return Err(invalid(format!("retained definition {id}"))); }
    Ok(Definition { catalogue, id })
}

fn bounds(site: &Site, definition: &model::Site) -> Vec<[V3; 2]> {
    definition.rooms.iter().filter(|room| room.restricted).map(|room|
        room.bounds.map(|point| std::array::from_fn(|axis| point[axis] + site.pos[axis]))).collect()
}

pub(super) async fn install_regions(world: &World, site: &Site) -> Result<(), CallError> {
    if site.dungeon_id.is_none() { return Ok(()); }
    let definition = definition(site)?;
    let (system, id, bounds) = (site.system, site.id, bounds(site, &definition));
    world.with(system, move |actor| actor.install_dungeon_regions(id, bounds)).await
        .ok_or_else(|| invalid("site actor disappeared"))?;
    Ok(())
}

pub(super) async fn arrive(db: &Db, world: &Arc<World>, site_id: i64, room: Option<i64>) -> Result<(), CallError> {
    let Some(snapshot) = state().sites.get(&site_id).cloned() else { return Ok(()) };
    let definition = definition(&snapshot)?;
    let room = room.unwrap_or(definition.entry);
    if definition.room(room).is_none() { return Err(invalid("arrival room")); }
    let instantiate = {
        let mut state = state();
        let Some(site) = state.sites.get_mut(&site_id) else { return Ok(()) };
        if site.run.loading { return Ok(()); }
        site.run.loading = true;
        !site.run.instantiated
    };
    let result = async {
        if instantiate { objects::instantiate(db, world, &snapshot, &definition).await?; }
        if let Some(site) = state().sites.get_mut(&site_id) { site.run.active_rooms.insert(room); }
        waves::advance(db, world, site_id).await
    }.await;
    if let Some(site) = state().sites.get_mut(&site_id) { site.run.loading = false; }
    result
}

pub(super) async fn hacked(db: &Db, world: &Arc<World>, site_id: i64) -> Result<(), CallError> {
    waves::advance(db, world, site_id).await
}

pub(super) fn consider_completion(db: &Db, world: &Arc<World>, site_id: i64, definition: &model::Site) {
    let system = {
        let mut state = state();
        let Some(site) = state.sites.get_mut(&site_id) else { return };
        let complete = match definition.completion {
            model::Completion::Encounters => !definition.waves.is_empty() && definition.waves.iter().all(|wave| site.run.cleared.contains(&wave.key)),
            model::Completion::Containers => site.containers.as_ref().is_some_and(|containers| !containers.is_empty() && containers.iter().all(|id| site.hacked.contains(id))),
            model::Completion::Resources => false,
        };
        if !complete || site.run.replacing { return; }
        site.run.replacing = true;
        site.system
    };
    let db = db.clone();
    let weak = Arc::downgrade(world);
    let delay = if definition.completion == model::Completion::Containers {
        infinity_config::game().npc.hacked_site_linger_secs
    } else { infinity_config::game().npc.cleared_site_linger_secs };
    world.schedule(system, seconds_to_ms(delay as f64), move |actor| actor.defer(async move {
        let Some(world) = weak.upgrade() else { return };
        if let Err(error) = replace_site(&db, &world, site_id).await {
            if let Some(site) = state().sites.get_mut(&site_id) { site.run.replacing = false; }
            warn!(target: "infinity_server::services::exploration", site_id, "site completion: {}", err_text(error));
        }
    }));
}

/// Compile admission checks every existing generation selector's complete union.
/// Naming/eligibility remains with the existing selector, not a second whitelist.
pub(crate) fn validate_coverage(sde: &Sde, definitions: &model::Definitions) -> Result<(), CallError> {
    for id in generation::candidate_ids(sde) {
        if !definitions.sites.contains_key(&id) { return Err(invalid(format!("generation candidate {id} is absent"))); }
    }
    Ok(())
}
