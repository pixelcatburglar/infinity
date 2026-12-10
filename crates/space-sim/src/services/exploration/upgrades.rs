//! Hub-generated sites use the existing persisted exploration lifetime and
//! landing engine. Public intervals and selections are immutable content;
//! private placement and probability draws are deterministic per source ordinal.
//! Durable jobs run only for an empty slot's deadline, never per ship or tick.
//! The process index below is publication bookkeeping, not site authority.
use super::*;
use infinity_storage::{dao::sov_upgrades::sites::{self as dao, Clock}, jobs::Job};
use crate::{lua::content::sov_upgrades::Effect as UpgradeEffect, scheduler};
use std::{collections::BTreeSet, future::Future, pin::Pin};
use infinity_storage::dao::jobs::sov_upgrades as deadlines;
#[derive(serde::Serialize, serde::Deserialize)]
struct Payload { hub: i64, site: Option<i64>, type_id: Option<i32>, epoch: Option<i64>, completed: bool }
mod spawning;
mod worker;
#[cfg(all(test, feature = "tests-content", feature = "tests-services", any(feature = "tests-gateway", all(feature = "tests-combat", feature = "tests-ships"))))]
pub(in crate::services) mod tests;

/// Server-owned durable job kind, separate from generic transient respawns.
const KIND: &str = deadlines::KIND;
#[derive(Default)]
struct Publications {
    origins: HashMap<i64, i64>,
    retiring: HashSet<i64>,
    gates: HashMap<i64, Arc<tokio::sync::Mutex<()>>>,
}
fn publications() -> MutexGuard<'static, Publications> {
    static INDEX: std::sync::LazyLock<Mutex<Publications>> = std::sync::LazyLock::new(Default::default);
    infinity_core::poison::lock_or_exit(INDEX.lock())
}
async fn gate(hub: i64) -> tokio::sync::OwnedMutexGuard<()> {
    let gate = publications().gates.entry(hub).or_default().clone();
    gate.lock_owned().await
}
pub(crate) fn remember(clocks: &[Clock]) {
    let mut index = publications();
    for clock in clocks {
        if let Some(site) = clock.site_id { index.origins.entry(site).or_insert(clock.hub); }
    }
}
pub(super) fn retiring(site: i64) -> bool { publications().retiring.contains(&site) }
pub(crate) async fn restore_sites(db: &Db, sites: &[i64]) -> Result<(), CallError> {
    let rows = deadlines::for_sites(db, sites).await.map_err(db_err)?;
    let mut index = publications();
    for row in rows {
        index.origins.entry(row.site).or_insert(row.hub);
        if row.completed { index.retiring.insert(row.site); }
    }
    Ok(())
}
async fn hide(world: &World, site_id: i64) {
    if !publications().retiring.insert(site_id) { return; }
    let site = state().sites.get(&site_id).cloned();
    if let Some(site) = site {
        broadcast_sites(world, site.system, &[], std::slice::from_ref(&site)).await;
    }
}
fn job_id(hub: i64) -> String { format!("sov-upgrade:sites:{hub}") }
pub(crate) fn registration() -> scheduler::Registration { scheduler::register(KIND, handle) }
fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Payload = serde_json::from_str(&job.payload)?;
        let expected = payload.site.map_or_else(|| job_id(payload.hub), deadlines::site_job_id);
        anyhow::ensure!(job.kind == KIND && job.id == expected, "invalid upgrade site job");
        let result = if let Some(site) = payload.site {
            worker::deadline(&db, &world, site, filetime_now()).await
        } else { worker::advance(&db, &world, payload.hub, filetime_now()).await };
        result.map_err(|error| anyhow::anyhow!("upgrade site job: {error:?}"))
    })
}
/// Called inside the allocation/clear transaction. The runner wakes after commit.
/// `applicable` excludes content security/faction bands after actual map selection.
/// There is no retry timer for an inapplicable band or an occupied slot.
pub(crate) async fn schedule(ex: &(impl Executor + ?Sized), hub: i64, clocks: &[Clock],
    applicable: Option<&BTreeSet<(i32, i64)>>) -> Result<(), CallError> {
    let ids: Vec<_> = clocks.iter().filter_map(|clock| clock.site_id).collect();
    let live = dao::existing(ex, &ids).await.map_err(db_err)?;
    let due = clocks.iter().filter(|clock| clock.eligible
        && clock.site_id.is_none_or(|id| !live.contains(&id))
        && applicable.is_none_or(|set| set.contains(&(clock.type_id, clock.effect_index))))
        .map(|clock| clock.next_spawn_at).min();
    if let Some(due_at) = due {
        let payload = serde_json::to_string(&Payload { hub, site: None, type_id: None, epoch: None, completed: false }).map_err(|error| CallError::Internal(error.into()))?;
        scheduler::schedule(ex, &Job { id: job_id(hub), kind: KIND.into(), due_at, payload }).await.map_err(db_err)?;
    } else { scheduler::cancel(ex, &job_id(hub)).await.map_err(db_err)?; }
    Ok(())
}

async fn site_deadline(ex: &(impl Executor + ?Sized), hub: i64, type_id: i32, epoch: i64, site: i64, due_at: i64, completed: bool) -> Result<(), CallError> {
    let payload = serde_json::to_string(&Payload { hub, site: Some(site), type_id: Some(type_id), epoch: Some(epoch), completed })
        .map_err(|error| CallError::Internal(error.into()))?;
    scheduler::schedule(ex, &Job { id: deadlines::site_job_id(site), kind: KIND.into(), due_at, payload }).await.map_err(db_err)?;
    Ok(())
}
#[cfg(all(test, feature = "tests-content", feature = "tests-services"))]
pub(crate) async fn cancel(ex: &(impl Executor + ?Sized), hub: i64) -> Result<(), infinity_storage::Error> {
    for row in deadlines::for_source(ex, hub).await? { dao::retire(ex, row.site).await?; }
    deadlines::cancel_source(ex, hub).await
}

pub(super) async fn complete_at(db: &Db, world: &World, site: i64, now: i64) -> Result<(), CallError> {
    transition_at(db,world,site,now,true).await.map(|_|())
}
pub(crate) async fn exhausted(db:&Db,world:&World,site:i64)->Result<bool,CallError> {
    transition_at(db,world,site,filetime_now(),false).await
}
async fn transition_at(db:&Db,world:&World,site:i64,now:i64,success:bool)->Result<bool,CallError> {
    if let Some(clock)=dao::by_site(db,site).await.map_err(db_err)? {
        let _gate=gate(clock.hub).await;
        worker::clear(db,world,clock,site,now,success).await?;
        return Ok(true);
    }
    if let Some(deadline)=deadlines::site(db,site).await.map_err(db_err)? {
        if !deadline.completed {
            let _gate=gate(deadline.hub).await;
            worker::complete_extra(db,world,&deadline,now,success).await?;
        }
        return Ok(true);
    }
    Ok(publications().origins.contains_key(&site))
}

/// Every source publication (even an unloaded source actor) reconciles its
/// bounded site identities. Allocation already deleted revoked persisted rows.
/// The gate orders this removal after any in-flight committed site publication.
pub(crate) async fn reconcile(db: &Db, world: &World, hub: i64) -> Result<(), CallError> {
    let _gate = gate(hub).await;
    let clocks = dao::list(db, hub).await.map_err(db_err)?;
    remember(&clocks);
    reconcile_locked(db, world, hub).await
}
async fn reconcile_locked(db: &Db, world: &World, hub: i64) -> Result<(), CallError> {
    for row in deadlines::for_source(db, hub).await.map_err(db_err)? {
        if row.completed { hide(world, row.site).await; }
        publications().origins.entry(row.site).or_insert(hub);
    }
    let ids: Vec<_> = publications().origins.iter().filter_map(|(&id, &source)| (source == hub).then_some(id)).collect();
    let live = dao::existing(db, &ids).await.map_err(db_err)?;
    for id in ids.into_iter().filter(|id| !live.contains(id)) {
        remove(world, id).await;
        publications().origins.remove(&id);
    }
    Ok(())
}
async fn remove(world: &World, id: i64) {
    publications().retiring.remove(&id);
    let Some(site) = state().sites.remove(&id) else { return };
    broadcast_sites(world, site.system, &[], std::slice::from_ref(&site)).await;
    world.with(site.system, move |actor| {
        let objects = site.containers.as_deref().unwrap_or_default();
        actor.remove_asteroid_field(site.id, objects);
        for id in objects { actor.remove_ball(*id); }
        for id in site.npcs.iter().flatten() { actor.remove_ball(*id); }
        for ball in site.run.scenery.iter() { actor.remove_ball(ball.id); }
        actor.remove_dungeon_regions(site.id);
    }).await;
}

/// Original exploration clearance delegates source-owned sites here. A revoked
/// clock is still recognized and can never fall through to generic replacement.
pub(super) async fn cleared(db: &Db, world: &World, site_id: i64) -> Result<bool, CallError> {
    let Some(clock) = dao::by_site(db, site_id).await.map_err(db_err)? else {
        if let Some(row) = deadlines::site(db, site_id).await.map_err(db_err)? {
            if row.due_at <= filetime_now() { worker::deadline(db, world, site_id, filetime_now()).await?; }
            return Ok(true);
        }
        if publications().origins.contains_key(&site_id) {
            remove(world, site_id).await;
            return Ok(true);
        }
        return Ok(false);
    };
    let _gate = gate(clock.hub).await;
    worker::clear(db, world, clock, site_id, filetime_now(), true).await?;
    Ok(true)
}

/// Detach earned can contents on source loss without reporting a successful
/// completion. The job's `completed` bit means cleanup-only, never a hack,
/// escalation, reward or progress fact.
pub(crate) async fn revoke(ex:&(impl Executor+?Sized),hub:i64,type_id:i32,epoch:i64,site:i64,now:i64)->Result<(),CallError> {
    let row=infinity_storage::dao::exploration::lock_site(ex,site).await.map_err(db_err)?;
    if row.as_ref().is_some_and(|row|!row.hacked.is_empty()) {
        site_deadline(ex,hub,type_id,epoch,site,
            now+infinity_core::time::filetime_ticks_from_seconds(infinity_config::game().npc.hacked_site_linger_secs),true).await?;
    } else {dao::retire(ex,site).await.map_err(db_err)?;}
    Ok(())
}
