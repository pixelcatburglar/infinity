//! Allocation-time site eligibility and actor publication bridge.
//! Public sovereignty terms come from retained upgrade content; persisted
//! clocks and concrete exploration sites are changed in one transaction.
//! Actor replacement only defers lifecycle work; it never runs SQL or Lua.
use infinity_service::call::{db_err, CallError};
use infinity_storage::{Executor, dao::sov_upgrades::sites::{self as dao, Clock}};
use infinity_core::time::filetime_ticks_from_seconds;
use crate::lua::content::sov_upgrades::{Definitions, Effect};
use crate::services::{exploration::upgrades, sov_upgrades::model::UpgradeEffectsSnapshot};
use crate::space::System;

pub(crate) async fn synchronize(ex: &(impl Executor + ?Sized), hub: i64, epoch: i64,
    definitions: &Definitions, online: &[i32], now: i64) -> Result<Vec<Clock>, CallError> {
    let mut clocks = dao::list(ex, hub).await.map_err(db_err)?;
    // An old owner never establishes the next owner's first-eligible time.
    // Remove the old source identity; a new clock is born only when ONLINE.
    for clock in clocks.iter().filter(|clock|clock.epoch!=epoch) {
        if let Some(site)=clock.site_id {upgrades::revoke(ex,hub,clock.type_id,clock.epoch,site,now).await?;}
        dao::discard(ex,clock).await.map_err(db_err)?;
    }
    clocks.retain(|clock|clock.epoch==epoch);
    for definition in &definitions.upgrades {
        for (index, effect) in definition.effects.iter().enumerate() {
            let Effect::Site { count, first_spawn_seconds, .. } = effect else { continue };
            for slot in 0..*count {
                if clocks.iter().any(|clock| clock.type_id == definition.type_id && clock.effect_index == index as i64 && clock.slot == slot) { continue; }
                if !online.contains(&definition.type_id) { continue; }
                let clock = Clock { hub, type_id: definition.type_id, effect_index: index as i64,
                    slot, epoch, eligible: true, next_spawn_at: now + filetime_ticks_from_seconds(*first_spawn_seconds),
                    spawned_at: None, ordinal: 0, site_id: None };
                dao::insert(ex, &clock).await.map_err(db_err)?;
                clocks.push(clock);
            }
        }
    }
    for clock in &mut clocks {
        let effect = definitions.upgrade(clock.type_id).and_then(|definition| definition.effects.get(clock.effect_index as usize));
        let eligible = online.contains(&clock.type_id) && matches!(effect, Some(Effect::Site { count, .. }) if clock.slot < *count);
        let mut after = clock.clone();
        if !eligible {
            if let Some(site)=clock.site_id {
                upgrades::revoke(ex,hub,clock.type_id,clock.epoch,site,now).await?;
                after.site_id=None;
                if let Some(Effect::Site {respawn_seconds,..})=effect {
                    after.next_spawn_at=now.max(clock.spawned_at.unwrap_or(now)+filetime_ticks_from_seconds(*respawn_seconds));
                }
            }
        }
        after.eligible = eligible;
        if after != *clock {
            if !dao::save(ex, clock, &after).await.map_err(db_err)? {
                return Err(CallError::Internal(anyhow::anyhow!("site clock changed under source system lock")));
            }
            *clock = after;
        }
    }
    // Additional escalations have the same source eligibility, but earned
    // container scenes detached for safe loot collection outlive source loss.
    for row in infinity_storage::dao::jobs::sov_upgrades::for_source(ex, hub).await.map_err(db_err)? {
        if !row.completed && (row.epoch != epoch || !online.contains(&row.type_id)) {
            upgrades::revoke(ex,hub,row.type_id,row.epoch,row.site,now).await?;
        }
    }
    upgrades::schedule(ex, hub, &clocks, None).await?;
    Ok(clocks)
}

pub(crate) fn replace(_system: &mut System, snapshot: &UpgradeEffectsSnapshot) {
    // Cold recovery rebuilds bookkeeping. Live publication also remembers
    // identities when the source actor is absent, then reconciles after commit.
    upgrades::remember(&snapshot.site_clocks);
}
