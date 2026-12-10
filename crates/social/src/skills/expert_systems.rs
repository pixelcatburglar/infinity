//! Expert-system installation, renewal and expiry business for expertSystemMgr.
//! Uses game expert installations and canonical skill timelines. Inventory custody
//! stays with the real runtime inventory adapter; duration overrides are unsupported.
use std::{collections::HashMap, sync::Arc};
use marshal::Value;
use infinity_core::{consts::FILETIME_DAY, messages};
use infinity_storage::dao::skills::expert_systems as dao;
use infinity_service::{call::{db_err, notify_error, CallError}, outbox::Notifications};
use infinity_sde::Sde;
use super::{completion, runtime::{SkillExecutor, SkillEffects}};

/// expertSystems/const.py: MAX_CHARACTER_INSTALLATIONS.
const MAX_ACTIVE: usize = 3;
/// expertSystems/const.py: MAX_INSTALLED_DURATION_TO_ALLOW_TOP_UP.
const RENEWAL_WINDOW: i64 = FILETIME_DAY * 30;
const EVENT: &str = "OnExpertSystemsUpdated";

pub fn map(rows: &[dao::ExpertSystem]) -> Value {
    Value::Dict(rows.iter().map(|row| (Value::Int(i64::from(row.type_id)), Value::Tuple(vec![Value::Int(row.installed_at), Value::Int(row.expires_at)]))).collect())
}
fn changed(outbox: &mut impl Notifications, char_id: i64, rows: &[dao::ExpertSystem], added: bool, type_id: i32) {
    outbox.notify_pilot(char_id, EVENT, vec![map(rows), Value::Bool(added), if type_id == 0 { Value::None } else { Value::Int(i64::from(type_id)) }]);
}
pub async fn current(ex: &(impl infinity_storage::Executor + ?Sized), character: i64, now: i64) -> Result<Value, CallError> {
    Ok(map(&dao::active(ex, character, now).await.map_err(db_err)?))
}

/// Captured before inventory consumption under the same character transaction.
pub struct Mutation {
    progress: completion::AdvanceResult,
    before: HashMap<i64, f64>,
    rows: Vec<dao::ExpertSystem>,
}
pub async fn begin_tx(tx: &(impl SkillExecutor + ?Sized), outbox: &mut impl SkillEffects, sde: &Arc<Sde>, char_id: i64, now: i64) -> Result<Mutation, CallError> {
    let progress = completion::advance_tx(tx, outbox, sde, char_id, now).await?;
    let before = super::runtime::attributes(tx, sde, char_id, now, None).await?;
    let rows = dao::lock_rows(tx, char_id).await.map_err(db_err)?;
    Ok(Mutation { progress, before, rows })
}

pub async fn finish_tx<O: SkillEffects>(tx: &(impl SkillExecutor + ?Sized), outbox: &mut O, sde: &Arc<Sde>, fences: &O::Fences,
    char_id: i64, now: i64, state: Mutation, type_id: i32, remove: bool) -> Result<(), CallError> {
    let Mutation { mut progress, before, rows } = state;
    let def = sde.expert_systems.get(type_id).ok_or_else(|| notify_error(messages::expert_systems::INVALID))?;
    let existing = rows.iter().find(|row| row.type_id == type_id);
    let added = existing.is_none();
    if remove {
        let row = existing.ok_or_else(|| notify_error(messages::expert_systems::NOT_INSTALLED))?;
        if !dao::delete(tx, char_id, type_id, row.expires_at).await.map_err(db_err)? { return Err(notify_error(messages::expert_systems::CHANGED_RETRY)); }
    } else if let Some(row) = existing {
        if def.hidden || def.retired || row.expires_at.saturating_sub(now) > RENEWAL_WINDOW { return Err(notify_error(messages::expert_systems::CANNOT_RENEW)); }
        let expires = row.expires_at.checked_add(def.duration_filetime).ok_or_else(|| notify_error(messages::expert_systems::DURATION_OVERFLOW))?;
        if !dao::renew(tx, char_id, type_id, row.expires_at, expires).await.map_err(db_err)? { return Err(notify_error(messages::expert_systems::CHANGED_RETRY)); }
    } else {
        if rows.len() >= MAX_ACTIVE { return Err(notify_error(messages::expert_systems::ACTIVE_LIMIT)); }
        let expires = now.checked_add(def.duration_filetime).ok_or_else(|| notify_error(messages::expert_systems::DURATION_OVERFLOW))?;
        if !dao::insert(tx, char_id, type_id, now, expires).await.map_err(db_err)? { return Err(notify_error(messages::expert_systems::CHANGED_RETRY)); }
    }
    super::training::retime_after_change_tx(tx, outbox, sde, char_id, now, &before, &mut progress).await?;
    // Emit a single final map after skill and brain notifications.
    progress.experts_changed = false;
    progress.brain_changed = true;
    let skills: Vec<_> = def.skills.iter().map(|(id, _)| *id).collect();
    completion::finish_tx(tx, outbox, sde, fences, char_id, now, &progress, &skills).await?;
    let active = dao::active(tx, char_id, now).await.map_err(db_err)?;
    changed(outbox, char_id, &active, !remove && added, type_id);
    Ok(())
}
