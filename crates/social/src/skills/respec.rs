//! Attribute remapping for eve/client/script/ui/shared/neocom/attributes.py.
//! Uses game.character_respec, skills, skill_queue, skill_history and jobs;
//! timed and bonus entitlements serialize with skill queue mutations.
//! A queue stays active while its head has a start time, including a zero-rate
//! head whose end is open; a remap retimes it without touching the pause intent.
//! The /setattr GM command shares this transaction core but writes only the
//! chosen bases without spending entitlements, and notifies the target pilot
//! instead of the calling client.
use super::{completion, training}; use infinity_service::call::{db_err, CallError}; use infinity_service::values::keyval;
use infinity_core::consts::FILETIME_DAY;
use infinity_storage::dao::{characters::{attributes, lookup}, skills::{queue, training as skill_dao}};
use infinity_service::call::notify_error;
use super::runtime::{SkillExecutor, SkillEffects};
use infinity_sde::Sde;
use infinity_core::consts::dogma::CHAR_ATTRIBUTES;
use marshal::Value;
use std::sync::Arc;
pub async fn info_tx(tx: &(impl infinity_storage::Executor + ?Sized), char_id: i64, now: i64) -> Result<Value, CallError> {
    infinity_storage::dao::characters::selection::lock_character(tx, char_id).await.map_err(db_err)?;
    let row = attributes::initialize_respec(tx, char_id, infinity_config::game().characters.free_respecs).await.map_err(db_err)?;
    Ok(info(row, now))
}
pub async fn get<D, O>(db: &D, char_id: i64, dispatch: impl FnOnce(Value, O) -> Result<Value, CallError> + Send) -> Result<Value, CallError>
where D: infinity_storage::transaction::TransactionContext<O>, O: Default + Send {
    let now = infinity_core::time::filetime_now();
    db.transaction(|tx, _: &mut O| Box::pin(async move {
        info_tx(tx, char_id, now).await
    }), |value, outbox| std::future::ready(dispatch(value, outbox))).await
}

/// Client eve/common/lib/appConst.py:1582-1585 remap interval and bounds.
const INTERVAL: i64 = 365 * FILETIME_DAY;
const MINIMUM: i64 = 17;
const MAXIMUM: i64 = 27;
const TOTAL: i64 = 99;

#[derive(Debug, PartialEq)]
pub enum Invalid { Malformed, Low, High, Misallocated }

pub fn parse(value: &Value) -> Result<[i32; 5], Invalid> {
    let Value::Dict(pairs) = value else { return Err(Invalid::Malformed) };
    if pairs.len() != CHAR_ATTRIBUTES.len() { return Err(Invalid::Malformed); }
    let mut numbers = [0_i64; 5];
    let mut seen = [false; 5];
    for (key, value) in pairs {
        let Value::Int(id) = key else { return Err(Invalid::Malformed) };
        let Value::Int(n) = value else { return Err(Invalid::Malformed) };
        let pos = CHAR_ATTRIBUTES.iter().position(|a| a == id).ok_or(Invalid::Malformed)?;
        if seen[pos] { return Err(Invalid::Malformed); }
        seen[pos] = true;
        numbers[pos] = *n;
    }
    if numbers.iter().any(|n| *n < MINIMUM) { return Err(Invalid::Low); }
    if numbers.iter().any(|n| *n > MAXIMUM) { return Err(Invalid::High); }
    if numbers.iter().sum::<i64>() != TOTAL { return Err(Invalid::Misallocated); }
    Ok(numbers.map(|n| n as i32))
}

pub fn invalid_error(reason: Invalid) -> CallError {
    let msg = match reason {
        Invalid::Malformed => return notify_error(infinity_core::messages::skills::INVALID_REMAP),
        Invalid::Low => infinity_core::messages::MSG_RESPEC_ATTRIBUTES_TOO_LOW,
        Invalid::High => infinity_core::messages::MSG_RESPEC_ATTRIBUTES_TOO_HIGH,
        Invalid::Misallocated => infinity_core::messages::MSG_RESPEC_ATTRIBUTES_MISALLOCATED,
    };
    CallError::User { msg: msg.into(), dict: vec![] }
}

fn too_soon(next: i64) -> CallError {
    CallError::User { msg: infinity_core::messages::MSG_RESPEC_TOO_SOON.into(), dict: vec![("nextTime".into(), Value::Int(next))] }
}

pub fn info(row: attributes::Respec, now: i64) -> Value {
    keyval([
        ("freeRespecs", Value::Int(row.free_respecs)),
        ("lastRespecDate", row.last_respec_date.map(Value::Int).unwrap_or(Value::None)),
        ("nextTimedRespec", Value::Int(row.next_timed_respec.unwrap_or(now))),
    ])
}


/// A player remap spends entitlements; a GM base write does not.
#[derive(Clone, Copy)]
pub enum ChangeKind { Remap, Gm }

/// Round a finite, nonnegative GM value into a base the integer column accepts.
/// The bound applies to the rounded result, so i32::MAX + 0.4 is accepted while
/// i32::MAX + 0.5 is not.
pub fn rounded_gm_base(value: f64) -> Result<i32, CallError> {
    let invalid = || notify_error(infinity_core::messages::gm::GM_SETATTR_USAGE);
    if !value.is_finite() || value < 0.0 { return Err(invalid()); }
    let rounded = value.round();
    if rounded > i32::MAX as f64 { return Err(invalid()); }
    Ok(rounded as i32)
}

/// One settlement boundary for both remap policies: natural completions and
/// expiries through `now` run once under the old attributes, only the accrued
/// finite interval banks, and the queue is rebuilt once under the new ones.
pub async fn apply_tx<O: SkillEffects>(tx: &(impl SkillExecutor + ?Sized), outbox: &mut O, sde: &Arc<Sde>, fences: &O::Fences, char_id: i64, bases: &[i32; 5], kind: ChangeKind, now: i64) -> Result<Value, CallError> {
    infinity_storage::dao::characters::selection::lock_character(tx, char_id).await.map_err(db_err)?;
    lookup::find(tx, "", Some(char_id)).await.map_err(db_err)?
        .ok_or_else(|| notify_error(infinity_core::messages::gm::gm_args_unknown_target(&char_id.to_string())))?;
    let state = attributes::initialize_respec(tx, char_id, infinity_config::game().characters.free_respecs).await.map_err(db_err)?;
    let remap = if let ChangeKind::Remap = kind {
        let timed = state.next_timed_respec.is_none_or(|date| date <= now);
        if !timed && state.free_respecs <= 0 { return Err(too_soon(state.next_timed_respec.unwrap_or(now))); }
        Some((if timed { state.free_respecs } else { state.free_respecs - 1 }, if timed { now + INTERVAL } else { state.next_timed_respec.unwrap_or(now) }))
    } else { None };
    let mut progress = completion::advance_tx(tx, outbox, sde, char_id, now).await?;
    let banked = training::in_training_sp(tx, char_id, now).await?;
    skill_dao::write_skills(tx, char_id, &training::plan_skills(&[], banked)).await.map_err(db_err)?;
    let rows = queue::list(tx, char_id).await.map_err(db_err)?;
    let active = rows.first().is_some_and(|row| row.start_time.is_some());
    let entries = rows.into_iter().map(|r| (i64::from(r.position), i64::from(r.type_id), i64::from(r.to_level))).collect();
    let saved = match remap {
        Some((free, next)) => attributes::save_respec(tx, char_id, bases, &state, free, now, next).await.map_err(db_err)?,
        None => attributes::save_bases(tx, char_id, bases, &state).await.map_err(db_err)?,
    };
    if !saved {
        return Err(notify_error(infinity_core::messages::skills::REMAP_UNAVAILABLE));
    }
    progress.brain_changed = true;
    training::save_settled_queue_tx(tx, outbox, sde, fences, char_id, entries, active, true, now, progress, &[]).await?;
    outbox.notify_pilot(char_id, "OnRespecInfoChanged", vec![]);
    Ok(Value::None)
}


#[cfg(test)] mod tests;
