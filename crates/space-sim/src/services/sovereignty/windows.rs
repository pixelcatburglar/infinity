//! Current-day claim windows and previous-prime daily freezes on the durable scheduler.
//! Immutable game.sov_windows rows carry claim/ADM/capital and retained policy
//! identities. A new claim seeds today atomically; daily freezes still plan tomorrow.
use std::{future::Future, pin::Pin, sync::Arc};
use infinity_core::{consts::{FILETIME_DAY, FILETIME_HOUR}, time::{filetime_day_start, filetime_now}};
use infinity_storage::{Executor, jobs::Job, dao::{jobs, sovereignty::{policy, systems, windows::{self, WindowRow}}}};
use infinity_service::call::{db_err, CallError};
use crate::{db::{Db, outbox::{dispatch_world, Outbox}}, lua, scheduler, space::World};
use super::{Resources, CommittedPublication};
pub(crate) mod boundary;
pub(crate) mod initial;

fn index_version(history:&super::indices::activation::PolicyHistory,now:i64)->Result<&str,CallError> {
    let ordinal=history.segment_at(now).ok_or_else(||db_err(anyhow::anyhow!("no active index policy at freeze")))?.ordinal;
    history.identities.iter().find(|row|row.ordinal==ordinal).map(|row|row.version.as_str()).ok_or_else(super::stale_error)
}

/// The one lock-free authored window planner for both claim-day and daily freezes.
fn plan_row(
    pin:&lua::content::PinnedPolicy,system:&systems::SystemRow,capital:&policy::PolicyRow,
    day:i64,now:i64,adm:f64,index_version:&str,
)->Result<WindowRow,CallError> {
    let prime=capital.current_prime_hour.unwrap_or(pin.initial_prime()?);
    let (starts_at,ends_at)=pin.window(day+prime*FILETIME_HOUR,adm)?;
    Ok(WindowRow {system_id:system.system_id,ownership_epoch:system.ownership_epoch,day,frozen_at:now,
        starts_at,ends_at,prime_hour:prime,capital:capital.current_capital_system==Some(system.system_id),
        adm,content_version:pin.version().into(),index_version:index_version.into(),state:0})
}
pub(crate) const KIND: &str = "sovereignty.windows";
pub(crate) fn id(alliance: i64) -> String { format!("sovereignty:windows:{alliance}") }
fn job(alliance: i64, due_at: i64) -> Job { Job { id: id(alliance), kind: KIND.into(), due_at, payload: alliance.to_string() } }
fn next_prime(now: i64, hour: i64) -> i64 {
    let today = filetime_day_start(now) + hour * FILETIME_HOUR;
    if today > now { today } else { today + FILETIME_DAY }
}
pub(crate) async fn schedule(ex: &(impl Executor + ?Sized), row: &policy::PolicyRow, now: i64) -> Result<(), CallError> {
    if let Some(hour) = row.current_prime_hour {
        scheduler::schedule(ex, &job(row.alliance_id, next_prime(now, hour))).await.map_err(db_err)?;
    }
    Ok(())
}
pub fn registration() -> scheduler::Registration { scheduler::register(KIND, handle) }
fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output=anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let alliance: i64 = job.payload.parse()?;
        anyhow::ensure!(job.kind == KIND && job.id == id(alliance), "invalid sovereignty freeze job");
        let resources = Resources { db, sde: world.sde().clone(), world };
        freeze(&resources, alliance, filetime_now()).await.map_err(|error| anyhow::anyhow!("vulnerability freeze failed: {error:?}"))
    })
}

pub(crate) async fn freeze(resources: &Resources, alliance: i64, now: i64) -> Result<(), CallError> {
    super::policy::council::run(resources, None, alliance, super::policy::council::Action::Advance, now).await?;
    loop {
        match freeze_once(resources, alliance, now).await {
            Err(error) if super::is_stale(&error) => continue,
            result => return result,
        }
    }
}
async fn freeze_once(resources: &Resources, alliance: i64, now: i64) -> Result<(), CallError> {
    let owned = systems::for_alliance(&resources.db, alliance).await.map_err(db_err)?;
    if owned.is_empty() { return Ok(()); }
    let expected = policy::read(&resources.db, alliance).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
    let pin = lua::content_policy("sovereignty")?;
    let day = filetime_day_start(now) + FILETIME_DAY;
    let ids: Vec<_> = owned.iter().map(|row| row.system_id).collect();
    let retained = lua::retained_policies()?;
    let (history, views) = super::indices::query::read_views(&resources.db, &resources.sde, &retained, Some(&ids), now).await?;
    let index_version = index_version(&history, now)?;
    let mut rows = Vec::with_capacity(owned.len());
    for system in &owned {
        let adm = views.iter().find(|view| view.system_id == system.system_id).ok_or_else(super::stale_error)?.defense_multiplier;
        rows.push(plan_row(&pin, system, &expected, day, now, adm, index_version)?);
    }
    let initialized = if expected.current_prime_hour.is_none() {
        pin.council("initialize_prime", &expected, &owned, None, None, now)?
    } else { expected.clone() };
    let _admitted = lua::admit_content(&pin)?;
    let frozen = Arc::new((owned, expected, rows, lua::content::PolicyPlan::Council(initialized)));
    let world = resources.world.clone();
    resources.db.transaction(|tx, outbox: &mut Outbox| {
        let frozen = frozen.clone();
        let retained = retained.clone();
        let history = history.clone();
        Box::pin(async move {
            let (owned, expected, rows, initialized) = &*frozen;
            infinity_storage::dao::lua_content::activations::lock_namespace(tx, lua::content::indices::NAMESPACE, false).await.map_err(db_err)?;
            if !retained.is_current(lua::content::indices::NAMESPACE, history.identities.last().map(|row| row.ordinal)) { return Err(super::stale_error()); }
            if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[alliance], &[], &[]).await.map_err(db_err)? { return Err(super::stale_error()); }
            if policy::lock(tx, alliance).await.map_err(db_err)? != *expected || systems::for_alliance(tx, alliance).await.map_err(db_err)? != *owned { return Err(super::stale_error()); }
            for system in owned { if systems::lock(tx, system.system_id).await.map_err(db_err)? != *system { return Err(super::stale_error()); } }
            let updated = super::policy::apply(tx, expected, initialized, now).await?;
            let observations = crate::dao::sovereignty::development::observations(tx, &owned.iter().map(|row| row.system_id).collect::<Vec<_>>()).await.map_err(db_err)?;
            for row in &observations {
                let view = super::indices::rules::project(row.development.as_ref(), row.system.as_ref(), row.capital.as_ref(), &history, row.system_id, now)?;
                if rows.iter().find(|window| window.system_id == row.system_id).is_none_or(|window| window.adm != view.defense_multiplier) { return Err(super::stale_error()); }
            }
            let mut inserted = Vec::new();
            for row in rows {
                if windows::insert(tx, row).await.map_err(db_err)? {
                    boundary::schedule(tx, row).await?;
                    inserted.push(row.clone());
                }
            }
            if updated == *expected { schedule(tx, &updated, now).await?; }
            outbox.sovereignty(CommittedPublication { windows: inserted,
                capitals: vec![super::CapitalPublication::new(updated, expected)], ..Default::default() });
            Ok(())
        })
    }, |value, outbox| async move { dispatch_world(value, outbox, &world) }).await
}
/// Restore durable daily jobs without rebuilding cancelled capital selections.
pub(crate) async fn seed(resources: &Resources, now: i64) -> Result<(), CallError> {
    let mut alliances: Vec<_> = systems::list(&resources.db).await.map_err(db_err)?.into_iter().filter_map(|row| row.alliance_id).collect();
    alliances.sort_unstable(); alliances.dedup();
    if alliances.is_empty() { return Ok(()); }
    let pin = lua::content_policy("sovereignty")?;
    for alliance in alliances {
        let row = policy::read(&resources.db, alliance).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
        let hour = row.current_prime_hour.unwrap_or(pin.initial_prime()?);
        jobs::seed(&resources.db, &job(alliance, next_prime(now, hour)), now).await.map_err(db_err)?;
    }
    scheduler::wake();
    Ok(())
}
