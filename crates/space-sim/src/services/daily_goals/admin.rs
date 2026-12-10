//! Authorized QA progress, regeneration and unpaid-right expiration.
//! Uses account roles, real sessions, the QA allowlist and persisted audit receipts;
//! no session role or client-supplied authority grants access.
pub(crate) mod closure;
use std::sync::Arc;
use infinity_core::consts::UUID_LEN;
use infinity_storage::dao::daily_goals::receipts::AuditRow;
use crate::{db::outbox::{self, Outbox}, progress::ApplyError};
use infinity_service::identity::Identity;
use infinity_social::daily_goals::admin::{self as business, authority, TxError};
use infinity_config::game::daily_goals::DailyGoalsConfig;
use super::{progress::admin as planner, Error, Resources, DAILY_GOALS_NAMESPACE};


/// Validate the original request before invoking Lua.
pub(crate) async fn authorize(resources: &Resources, identity: &Identity, user: i64, request_uuid: &[u8], config: &DailyGoalsConfig) -> Result<(), Error> {
    if request_uuid.len() != UUID_LEN { return Err(Error::Invalid); }
    let session = resources.world.online_session(identity.char_id).ok_or(Error::Forbidden)?;
    if session.user_id != Some(user) || session.character_id != identity.char_id { return Err(Error::Forbidden); }
    authority(&resources.db, user, identity.char_id, config).await
}

impl From<ApplyError> for TxError {
    fn from(e: ApplyError) -> Self { match e { ApplyError::Reprepare => Self::Stale, ApplyError::Call(e) | ApplyError::Permanent(e) => Self::Domain(Error::Internal(e)), ApplyError::Terminal => Self::Domain(Error::Unavailable) } }
}

/// Apply one UUID-scoped increment and its audit in the same transaction.
pub(crate) async fn progress(resources: &Resources, identity: &Identity, user: i64, request_uuid: &[u8], target: i64, goal: &str, increment: u64, config: &DailyGoalsConfig, at: i64) -> Result<(), Error> {
    authorize(resources, identity, user, request_uuid, config).await?;
    let actor = identity.char_id;
    let config = Arc::new(config.clone());
    if target != identity.char_id { return Err(Error::Forbidden); }
    let goal = infinity_content::uuid_text::format(&infinity_content::uuid_text::parse(goal, infinity_content::uuid_text::Case::Either).ok_or(Error::Invalid)?);
    let uuid = infinity_content::uuid_text::format(request_uuid.try_into().map_err(|_| Error::Invalid)?);
    let payload = serde_json::json!({"increment": increment.to_string()});
    let current = crate::lua::content_policy(DAILY_GOALS_NAMESPACE).map_err(Error::from)?;
    let _admission = crate::lua::admit_content(&current).map_err(Error::from)?;
    loop {
        authorize(resources, identity, user, request_uuid, &config).await?;
        if business::replay(&resources.db, &uuid, identity.char_id, target, &goal, &payload).await?.is_some() { return Ok(()); }
        let prepared = planner::prepare(resources, user, target, &goal, increment, at).await?;
        let audit = AuditRow { audit_id: uuid.clone(), actor_id: identity.char_id, subject_id: target, goal_id: goal.clone(), operation: "progress".into(), payload: payload.to_string(), before_state: prepared.before, after_state: prepared.after, recorded_at: at };
        let prepared = Arc::new(super::progress::prepare::PreparedChange(prepared.change));
        let audit = Arc::new(audit);
        let payload = Arc::new(payload.clone());
        let goal = Arc::new(goal.clone());
        let result = resources.db.transaction::<_, _, TxError, Outbox, _, _, _>(|tx, outbox| {
            let prepared = Arc::clone(&prepared);
            let audit = Arc::clone(&audit);
            let payload = Arc::clone(&payload);
            let goal = Arc::clone(&goal);
            let config = Arc::clone(&config);
            Box::pin(async move { business::apply(tx, outbox, user, actor, target, &goal, &payload, &config, &audit, &prepared.0).await })
        }, |value, outbox| std::future::ready(outbox::dispatch_world(value, outbox, &resources.world).map_err(|e| TxError::Domain(Error::Internal(e))))).await;
        match result { Ok(()) => return Ok(()), Err(TxError::Stale) => continue, Err(TxError::Domain(error)) => return Err(error) }
    }
}

#[cfg(all(test, feature = "tests-content"))] mod tests;
