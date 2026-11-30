//! Daily Alpha injector cooldowns in `game.character_alpha_injections` and `game.jobs`.
//! `skillsvc.py` consumes GetNextAlphaInjectionDateTime and OnAlphaInjectionAvailable;
//! other Alpha gameplay restrictions are not modelled here.
use infinity_core::{consts::FILETIME_DAY, messages};
use infinity_storage::{dao::skills::alpha_injections as dao, Executor, jobs::Job}; use infinity_service::call::{db_err, notify_error, user_error, CallError}; use infinity_service::identity::Identity;
use serde::{Deserialize, Serialize};

/// Client inventorycommon/const.py daily Alpha injector.
pub const TYPE_ID: i32 = 46375;
pub const KIND: &str = "alpha-injection-available";
/// Server policy: one use per rolling 24 hours, measured from settlement.
const COOLDOWN: i64 = FILETIME_DAY;

#[derive(Clone, Serialize, Deserialize)]
pub struct Payload { pub char_id: i64, pub expected: i64 }

pub async fn next(identity: &Identity, db: &(impl Executor + ?Sized)) -> Result<i64, CallError> {
    if identity.char_id <= 0 { return Err(super::trading::refusal()); }
    dao::next(db, identity.char_id).await.map_err(db_err)
}

pub async fn check_tx(tx: &(impl Executor + ?Sized), char_id: i64, grade: i16, now: i64) -> Result<i64, CallError> {
    if grade != infinity_service::subscriptions::ALPHA {
        return Err(notify_error(messages::skills::ALPHA_INJECTOR_REQUIRES_ALPHA));
    }
    if dao::next(tx, char_id).await.map_err(db_err)? > now {
        return Err(user_error(messages::MSG_ALREADY_INJECTED_TODAY, vec![]));
    }
    now.checked_add(COOLDOWN).ok_or_else(super::trading::refusal)
}

pub async fn claim_tx(tx: &(impl Executor + ?Sized), char_id: i64, now: i64, expected: i64) -> Result<(), CallError> {
    if !dao::claim(tx, char_id, now, expected).await.map_err(db_err)? {
        return Err(user_error(messages::MSG_ALREADY_INJECTED_TODAY, vec![]));
    }
    let payload = Payload { char_id, expected };
    let job = Job { id: format!("{KIND}:{char_id}:{expected}"), kind: KIND.into(), due_at: expected, payload: serde_json::to_string(&payload).map_err(db_err)? };
    infinity_storage::dao::jobs::schedule(tx, &job, infinity_core::time::filetime_now()).await.map_err(db_err)?;
    Ok(())
}
pub async fn available_tx(tx: &(impl Executor + ?Sized), outbox: &mut impl infinity_service::outbox::Notifications, payload: &Payload, now: i64) -> Result<(), CallError> {
    if dao::mark_available(tx, payload.char_id, payload.expected, now).await.map_err(db_err)? {
        outbox.notify_pilot(payload.char_id, "OnAlphaInjectionAvailable", vec![]);
    }
    Ok(())
}

