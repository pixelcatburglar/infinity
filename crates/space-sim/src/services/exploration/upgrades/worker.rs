//! Low-frequency durable deadline and actual-clear workers. Source system locks
//! serialize these transitions with the allocation transaction; a slot stores
//! one real site identity and one ordinal, including failed probability draws.
use super::*;
use infinity_core::time::filetime_ticks_from_seconds;
use infinity_storage::dao::sovereignty::systems;
use crate::services::sov_upgrades::{model::ONLINE, simulation::State as UpgradeState};

fn changed() -> CallError { CallError::Internal(anyhow::anyhow!("upgrade site clock changed under source lock")) }
async fn save(ex: &(impl Executor + ?Sized), before: &Clock, after: &Clock) -> Result<(), CallError> {
    if !dao::save(ex, before, after).await.map_err(db_err)? { return Err(changed()); }
    Ok(())
}
fn valid(state: &UpgradeState, owner: &infinity_storage::dao::sovereignty::systems::SystemRow, clock: &Clock) -> bool {
    clock.eligible && !state.row.frozen && clock.epoch == owner.ownership_epoch
        && state.row.epoch == owner.ownership_epoch && owner.hub_item_id == Some(clock.hub)
        && owner.alliance_id.is_some() && state.upgrades.iter().any(|upgrade|
            upgrade.type_id == clock.type_id && upgrade.power_state == ONLINE)
}
fn applicable(sde: &Sde, source: i64, state: &UpgradeState, clocks: &[Clock]) -> Result<BTreeSet<(i32, i64)>, CallError> {
    let mut result = BTreeSet::new();
    for clock in clocks {
        if spawning::applies(sde, &state.definitions, source, spawning::effect(&state.definitions, clock)?)? {
            result.insert((clock.type_id, clock.effect_index));
        }
    }
    Ok(result)
}

pub(super) async fn advance(db: &Db, world: &Arc<World>, hub: i64, now: i64) -> Result<(), CallError> {
    let _gate = gate(hub).await;
    let Some(source) = dao::source_system(db, hub).await.map_err(db_err)? else {
        reconcile_locked(db, world, hub).await?;
        return Ok(());
    };
    // Initializes the existing exploration identity allocator and cold scene,
    // not a second slot generator. No lifecycle transaction calls World.
    ensure_loaded(db, world, source).await?;
    let sde = world.sde().clone();
    let generated = db.transaction(
        |tx, _: &mut Outbox<()>| {
            let sde = sde.clone();
            Box::pin(async move {
                let owner = systems::lock(tx, source).await.map_err(db_err)?;
                let Some(mut state) = UpgradeState::load(tx, hub).await? else { return Ok(Vec::new()) };
                // Exhaustion and generation can be claimed together. Evaluate
                // current fuel before spawning, even if exhaustion's job waits.
                state.settle(now);
                let mut clocks = dao::list(tx, hub).await.map_err(db_err)?;
                let allowed = applicable(&sde, source, &state, &clocks)?;
                let mut generated = Vec::new();
                for clock in &mut clocks {
                    let before = clock.clone();
                    if let Some(id) = clock.site_id {
                        if let Some(row) = infinity_storage::dao::exploration::lock_site(tx, id).await.map_err(db_err)? {
                            if valid(&state, &owner, clock) {
                                if !super::super::state().sites.contains_key(&id) { generated.push(site_from_row(row)); }
                                continue;
                            }
                            dao::retire(tx, id).await.map_err(db_err)?;
                        }
                        clock.site_id = None;
                    }
                    if !valid(&state, &owner, clock) {
                        clock.eligible = false;
                    } else if allowed.contains(&(clock.type_id, clock.effect_index)) && clock.next_spawn_at <= now {
                        let effect = spawning::effect(&state.definitions, clock)?;
                        let UpgradeEffect::Site { selection, respawn_seconds, .. } = effect else { return Err(changed()) };
                        let success = spawning::Draw::new(clock, "spawn-chance").unit() < selection.spawn_chance;
                        if success {
                            let site = spawning::prepare(tx, &sde, &state.definitions, source, clock, effect, None).await?;
                            save_site(tx, &site).await?;
                            site_deadline(tx, clock.hub, clock.type_id, clock.epoch, site.id, now + filetime_ticks_from_seconds(selection.lifetime_seconds), false).await?;
                            clock.site_id = Some(site.id);
                            clock.spawned_at = Some(now);
                            generated.push(site);
                        }
                        // Missed offline windows never accumulate multiple rolls.
                        clock.next_spawn_at = now + filetime_ticks_from_seconds(*respawn_seconds);
                        clock.ordinal += 1;
                    }
                    if *clock != before { save(tx, &before, clock).await?; }
                }
                schedule(tx, hub, &clocks, Some(&allowed)).await?;
                Ok(generated)
            })
        },
        |generated, _: Outbox<()>| async move { scheduler::wake(); Ok(generated) },
    ).await?;
    let clocks = dao::list(db, hub).await.map_err(db_err)?;
    remember(&clocks);
    for site in generated { publish(world, site).await?; }
    reconcile_locked(db, world, hub).await
}
async fn publish(world: &World, site: Site) -> Result<(), CallError> {
    world.system(site.system).await.map_err(CallError::Internal)?;
    dungeons::install_regions(world, &site).await?;
    state().sites.insert(site.id, site.clone());
    broadcast_sites(world, site.system, std::slice::from_ref(&site), &[]).await;
    Ok(())
}

pub(super) async fn clear(db: &Db, world: &World, expected: Clock, site_id: i64, now: i64, complete: bool) -> Result<(), CallError> {
    let hub = expected.hub;
    let Some(source) = dao::source_system(db, hub).await.map_err(db_err)? else {
        // Source destruction already deleted rows in its transaction.
        remove(world, site_id).await;
        return Ok(());
    };
    let sde = world.sde().clone();
    let (generated, retained) = db.transaction(
        |tx, _: &mut Outbox<()>| {
            let sde = sde.clone();
            Box::pin(async move {
                let owner = systems::lock(tx, source).await.map_err(db_err)?;
                let Some(mut state) = UpgradeState::load(tx, hub).await? else { return Ok((None, false)) };
                state.settle(now);
                let mut clocks = dao::list(tx, hub).await.map_err(db_err)?;
                let Some(clock) = clocks.iter_mut().find(|clock| clock.site_id == Some(site_id)) else { return Ok((None, true)) };
                let before = clock.clone();
                let effect = spawning::effect(&state.definitions, clock)?;
                let UpgradeEffect::Site { respawn_seconds, selection, .. } = effect else { return Err(changed()) };
                let old = infinity_storage::dao::exploration::lock_site(tx, site_id).await.map_err(db_err)?.map(site_from_row);
                let active = valid(&state, &owner, clock);
                // Only a durable, completed normal site can roll once. The
                // distinct escalation candidate set prevents escalation chains.
                let escalation = complete && active && old.as_ref().is_some_and(|site|
                    site.dungeon_id.is_some_and(|id| selection.candidates.contains(&id)))
                    && selection.escalation.as_ref().is_some_and(|policy|
                        spawning::Draw::new(clock, "clear-escalation").unit() < policy.chance);
                let retained = old.as_ref().map(dungeons::definition).transpose()?
                    .is_some_and(|definition| definition.completion == crate::lua::content::exploration_dungeons::Completion::Containers)
                    && (complete || old.as_ref().is_some_and(|site|!site.hacked.is_empty()));
                if retained {
                    site_deadline(tx, clock.hub, clock.type_id, clock.epoch, site_id, now + filetime_ticks_from_seconds(infinity_config::game().npc.hacked_site_linger_secs), true).await?;
                } else {
                    dao::retire(tx, site_id).await.map_err(db_err)?;
                    scheduler::cancel(tx, &deadlines::site_job_id(site_id)).await.map_err(db_err)?;
                }
                clock.site_id = None;
                clock.eligible = active;
                clock.next_spawn_at = now.max(clock.spawned_at.unwrap_or(now) + filetime_ticks_from_seconds(*respawn_seconds));
                let new = if escalation {
                    let source_dungeon = old.as_ref().and_then(|site|site.dungeon_id).ok_or_else(changed)?;
                    let site = spawning::prepare(tx, &sde, &state.definitions, source, clock, effect, Some(source_dungeon)).await?;
                    save_site(tx, &site).await?;
                    let lifetime = selection.escalation.as_ref().ok_or_else(changed)?.lifetime_seconds;
                    site_deadline(tx, clock.hub, clock.type_id, clock.epoch, site.id, now + filetime_ticks_from_seconds(lifetime), false).await?;
                    clock.ordinal += 1;
                    Some(site)
                } else { None };
                save(tx, &before, clock).await?;
                let allowed = applicable(&sde, source, &state, &clocks)?;
                schedule(tx, hub, &clocks, Some(&allowed)).await?;
                Ok((new, retained))
            })
        },
        |generated, _: Outbox<()>| async move { scheduler::wake(); Ok(generated) },
    ).await?;
    if !retained {
        remove(world, site_id).await;
        publications().origins.remove(&site_id);
    }
    let clocks = dao::list(db, hub).await.map_err(db_err)?;
    remember(&clocks);
    if let Some(site) = generated { publish(world, site).await?; }
    reconcile_locked(db, world, hub).await
}

/// The same durable handler retires a completed old generation or expires an
/// uncompleted active one. Neither branch can target a replacement's new ID.
pub(super) async fn deadline(db: &Db, world: &World, site_id: i64, now: i64) -> Result<(), CallError> {
    let Some(expected) = deadlines::site(db, site_id).await.map_err(db_err)? else { return Ok(()) };
    if expected.due_at > now { return Ok(()); }
    let _gate = gate(expected.hub).await;
    let Some(expected) = deadlines::site(db, site_id).await.map_err(db_err)? else { return Ok(()) };
    if expected.due_at > now { return Ok(()); }
    if !expected.completed {
        if let Some(clock) = dao::by_site(db, site_id).await.map_err(db_err)? {
            if clock.epoch == expected.epoch {
                return clear(db, world, clock, site_id, now, false).await;
            }
        }
    }
    db.transaction(|tx, _: &mut Outbox<()>| Box::pin(async move {
        dao::retire(tx, site_id).await.map_err(db_err)?;
        scheduler::cancel(tx, &deadlines::site_job_id(site_id)).await.map_err(db_err)?;
        Ok::<_, CallError>(())
    }), |(), _: Outbox<()>| async { Ok(()) }).await?;
    remove(world, site_id).await;
    publications().origins.remove(&site_id);
    Ok(())
}

/// Extra escalation completion never rolls a second escalation or changes the
/// ordinary source slot. Earned containers retain the original loot window.
pub(super) async fn complete_extra(db: &Db, world: &World, expected: &deadlines::SiteDeadline, now: i64, success: bool) -> Result<(), CallError> {
    let source = expected.clone();
    let retained = db.transaction(|tx, _: &mut Outbox<()>| {
        let source = source.clone();
        Box::pin(async move {
            if let Some(system) = dao::source_system(tx, source.hub).await.map_err(db_err)? {
                systems::lock(tx, system).await.map_err(db_err)?;
            }
            let Some(current) = deadlines::site(tx, source.site).await.map_err(db_err)? else { return Ok(true) };
            if current.completed { return Ok(true); }
            let Some(old) = infinity_storage::dao::exploration::lock_site(tx, source.site).await.map_err(db_err)? else { return Ok(false) };
            let old=site_from_row(old);
            let retained = dungeons::definition(&old)?.completion
                == crate::lua::content::exploration_dungeons::Completion::Containers && (success || !old.hacked.is_empty());
            if retained {
                site_deadline(tx, source.hub, source.type_id, source.epoch, source.site,
                    now + filetime_ticks_from_seconds(infinity_config::game().npc.hacked_site_linger_secs), true).await?;
            } else {
                dao::retire(tx, source.site).await.map_err(db_err)?;
                scheduler::cancel(tx, &deadlines::site_job_id(source.site)).await.map_err(db_err)?;
            }
            Ok::<_, CallError>(retained)
        })
    }, |retained, _: Outbox<()>| async move { scheduler::wake(); Ok(retained) }).await?;
    if !retained {
        remove(world, expected.site).await;
        publications().origins.remove(&expected.site);
    } else { hide(world, expected.site).await; }
    Ok(())
}
