//! One exploration content consumer for geometry, resources, encounters and gates.
//! Runtime state belongs to the existing site lifetime; actor spawn-group callbacks
//! survive NPC sleep and never restart an already-started wave. Immutable definitions
//! resolve by the site's durable content version, not the currently active package.
//! Successful contributor IDs and the completion fence live on the durable site.
//! Only committed NPC deaths satisfy encounters; removing a group is not a kill.
use super::*;
use crate::lua::content::exploration_dungeons as model;
mod objects;
mod waves;
pub(super) mod gates;
pub(crate) mod cold;
pub(crate) mod instances;
pub(in crate::services) mod hacking;

#[derive(Clone, Default)]
pub(super) struct Run {
    pub loading: bool,
    pub instantiated: bool,
    pub active_rooms: HashSet<i64>,
    pub started: HashSet<String>,
    pub cleared: HashSet<String>,
    pub countdowns: HashMap<String, bool>,
    pub responses: HashMap<i64, hacking::Response>,
    pub scenery: Arc<Vec<Ball>>,
    pub gates: Vec<(i64, i64, usize)>,
    pub replacing: bool,
    pub killed: HashSet<i64>,
    pub encounter_failed: bool,
    pub instance: Option<instances::Instance>,
    pub members: Vec<infinity_storage::dao::dungeon_instances::Member>,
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
    let namespace = if site.run.instance.is_some() {
        crate::lua::content::mercenary_activities::NAMESPACE
    } else { model::NAMESPACE };
    let pin = crate::lua::retained_content(namespace, version)?;
    let catalogue = if site.run.instance.is_some() {
        pin.mercenary_activities().ok_or_else(|| invalid("activity package domain"))?.dungeons.clone()
    } else { pin.exploration_dungeons().ok_or_else(|| invalid("package domain"))?.clone() };
    if !catalogue.sites.contains_key(&id) { return Err(invalid(format!("retained definition {id}"))); }
    Ok(Definition { catalogue, id })
}

fn bounds(site: &Site, definition: &model::Site) -> Vec<[V3; 2]> {
    definition.rooms.iter().filter(|room| room.restricted).map(|room|
        room.bounds.map(|point| std::array::from_fn(|axis| point[axis] + site.pos[axis]))).collect()
}

pub(super) async fn install_regions(world: &World, site: &Site) -> Result<(), CallError> {
    if site.dungeon_id.is_none() || !instances::active(site) { return Ok(()); }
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
    if !instances::active(&snapshot) || !instances::enter(db, world, site_id, room).await? { return Ok(()); }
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
    // Legacy containers have no compiled scene to advance after a successful hack.
    if !state().sites.get(&site_id).is_some_and(|site| site.dungeon_id.is_some()) {
        return Ok(());
    }
    waves::advance(db, world, site_id).await?;
    hacking::exhausted(db,world,site_id).await
}

/// Locate only live encounter members, never scenery or unrelated belt rats.
pub(crate) fn npc_site(npc: i64) -> Option<i64> {
    state().sites.values().find(|site| site.npcs.as_ref().is_some_and(|members| members.contains(&npc))).map(|site| site.id)
}

/// Called after the death transaction commits, before actor destruction can
/// dispatch its group-clear callback (including the existing replay path).
pub(crate) fn npc_killed(npc: i64) {
    if let Some(site) = state().sites.values_mut().find(|site| site.npcs.as_ref().is_some_and(|members| members.contains(&npc))) {
        site.run.killed.insert(npc);
        if let Some(member) = site.run.members.iter_mut().find(|m| m.npc_id == npc) { member.dead = true; }
    }
}

pub(super) async fn complete_in<E>(tx: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, site: &Site,
    kind: infinity_service::facts::SiteKind, at: i64) -> Result<(), CallError> {
    let Some(dungeon_type) = site.dungeon_id else { return Ok(()) };
    let rule=if kind==infinity_service::facts::SiteKind::Combat {
        infinity_storage::dao::exploration::CompletionRule::Combat
    } else {objects::completion_rule(site)?};
    if let Some(participants) = infinity_storage::dao::exploration::complete_site(
        tx, site.id, at, &rule).await.map_err(db_err)? {
        outbox.event_from(crate::db::outbox::SourceKey::canonical("ExplorationSiteCompleted", site.id, 0),
            crate::lua::events::GameEvent::ExplorationSiteCompleted {
                site_id: site.id, dungeon_type, archetype: site.archetype, kind, participants,
                system_id: site.system, occurred_at: at,
            });
    }
    Ok(())
}

pub(super) async fn consider_completion(db: &Db, world: &Arc<World>, site_id: i64, definition: &model::Site) -> Result<(), CallError> {
    let snapshot = {
        let mut state = state();
        let Some(site) = state.sites.get_mut(&site_id) else { return Ok(()) };
        let complete = match definition.completion {
            model::Completion::Encounters => !definition.waves.is_empty() && definition.waves.iter().all(|wave| site.run.cleared.contains(&wave.key)),
            model::Completion::Containers=>objects::completion_rule(site)?
                .accepts(site.containers.as_deref().unwrap_or(&[]),&site.hacked),
            model::Completion::Resources => false,
        };
        if !complete || site.run.replacing { return Ok(()); }
        site.run.replacing = true;
        site.clone()
    };
    if snapshot.run.instance.is_some() {
        if snapshot.run.encounter_failed { return Err(invalid("required activity NPC removed without a committed kill")); }
        return instances::publish_values(world, site_id, true).await;
    }
    // Memory decides when to check, but only the committed terminal authorizes
    // successful upgrade replacement. Removed required cans cannot shorten proof.
    if definition.completion==model::Completion::Containers {
        match infinity_storage::dao::exploration::is_complete(db,site_id).await.map_err(db_err) {
            Ok(true)=>{},
            result=>{
                if let Some(site)=state().sites.get_mut(&site_id) {site.run.replacing=false;}
                return result.map(|_|());
            }
        }
    }
    // Hacking completion is already journalled in the final successful hack
    // transaction. Encounter completion follows the committed last-death callback.
    if definition.completion == model::Completion::Encounters && !snapshot.run.encounter_failed {
        let at = filetime_now();
        let result = db.transaction(
            |tx, outbox: &mut Outbox<()>| {
                let site = snapshot.clone();
                Box::pin(async move {
                    if infinity_storage::dao::exploration::lock_site(tx, site.id).await.map_err(db_err)?.is_some() {
                        complete_in(tx, outbox, &site, infinity_service::facts::SiteKind::Combat, at).await?;
                    }
                    Ok::<(), CallError>(())
                })
            },
            |(), outbox| async move {
                for effect in outbox.into_entries() {
                    if let Effect::Notification(notification) = effect { notification.dispatch(world, None)?; }
                }
                Ok(())
            },
        ).await;
        if let Err(error) = result {
            if let Some(site) = state().sites.get_mut(&site_id) { site.run.replacing = false; }
            return Err(error);
        }
    }
    // A failed encounter can retire its source but is never a successful clear
    // and must not roll an escalation or publish a completion achievement.
    let transition=if snapshot.run.encounter_failed {
        super::upgrades::exhausted(db,world,site_id).await.map(|_|())
    } else {
        super::upgrades::complete_at(db,world,site_id,filetime_now()).await
    };
    if let Err(error)=transition {
        if let Some(site)=state().sites.get_mut(&site_id) {site.run.replacing=false;}
        return Err(error);
    }
    schedule_retirement(db,world,site_id,snapshot.system,definition.completion==model::Completion::Containers);
    Ok(())
}

pub(super) fn retire_after_linger(db:&Db,world:&Arc<World>,site_id:i64,containers:bool) {
    let system={
        let mut state=state();
        let Some(site)=state.sites.get_mut(&site_id) else {return};
        if site.run.replacing {return;}
        site.run.replacing=true;
        site.system
    };
    schedule_retirement(db,world,site_id,system,containers);
}

fn schedule_retirement(db:&Db,world:&Arc<World>,site_id:i64,system:i64,containers:bool) {
    let db=db.clone();
    let weak=Arc::downgrade(world);
    let delay=if containers {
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
