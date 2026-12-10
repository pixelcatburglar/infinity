//! QA slash operations using retained assignment plans and the managed runner.
//! Lua preparation and current-list projection run outside SQL; mutations and
//! audit rows commit together, then use the ordinary daily current notice.
use std::{collections::HashMap, sync::Arc};
use infinity_config::game::daily_goals::DailyGoalsConfig;
use infinity_service::identity::Identity;
use infinity_social::daily_goals::{admin::closure as business, assignment};
use infinity_storage::dao::daily_goals::{instances, periods, receipts::AuditRow};
use crate::db::outbox::{self, Outbox};
use super::super::{Error, Resources, queries, wire};

async fn publish(resources: &Resources, user: i64, character: i64, at: i64, bounds: &periods::Bounds, mut outbox: Outbox) -> Result<(), Error> {
    let views = queries::load_current_authorized(resources, user, character, at, bounds, HashMap::new()).await?;
    outbox.notify_gateway(wire::current_notice(character, &views)?);
    outbox::dispatch_world((), outbox, &resources.world).map_err(Error::from)
}

pub(crate) async fn regenerate(resources: &Resources, identity: &Identity, user: i64, request: &[u8], config: &DailyGoalsConfig, at: i64) -> Result<(), Error> {
    super::authorize(resources, identity, user, request, config).await?;
    if !config.enabled { return Err(Error::Unavailable); }
    let current = crate::lua::content_policy(super::DAILY_GOALS_NAMESPACE).map_err(Error::from)?;
    let _admission = crate::lua::admit_content(&current).map_err(Error::from)?;
    let outcome = super::super::assignment::ensure_at(resources, user, identity.char_id, at, false).await?;
    let before = outcome.day.ok_or(Error::Unavailable)?;
    let pin = resources.policies.resolve(&before.namespace, &before.version)?;
    let generation = before.generation.checked_add(1).ok_or(Error::Unavailable)?;
    let prepared = Arc::new(assignment::prepare(&resources.sde, &pin, "day", before.period_start, before.period_end, identity.char_id, at, generation)?);
    let goals = Arc::new(instances::period(&resources.db, identity.char_id, "day", before.period_start).await?);
    let anchor = goals.first().ok_or(Error::Unavailable)?.goal_id.clone();
    let audit = Arc::new(AuditRow { audit_id: infinity_content::uuid_text::format(request.try_into().map_err(|_| Error::Invalid)?), actor_id: identity.char_id, subject_id: identity.char_id, goal_id: anchor, operation: "regen".into(), payload: serde_json::json!({"day_start":before.period_start}).to_string(), before_state: serde_json::json!({"generation":before.generation,"revision":before.revision}).to_string(), after_state: serde_json::json!({"generation":generation,"revision":before.revision+1}).to_string(), recorded_at: at });
    resources.db.transaction::<_, _, Error, Outbox, _, _, _>(|tx, _| {
        let before = before.clone(); let goals = Arc::clone(&goals); let prepared = Arc::clone(&prepared); let audit = Arc::clone(&audit);
        Box::pin(async move { business::regenerate(tx, &before, &goals, &prepared, &audit).await })
    }, |(), outbox| publish(resources, user, identity.char_id, at, &outcome.bounds, outbox)).await
}

pub(crate) async fn expire(resources: &Resources, identity: &Identity, user: i64, request: &[u8], goal: &str, config: &DailyGoalsConfig, at: i64) -> Result<(), Error> {
    super::authorize(resources, identity, user, request, config).await?;
    let id = infinity_content::uuid_text::parse(goal, infinity_content::uuid_text::Case::Either).ok_or(Error::Invalid)?;
    let goal = Arc::new(infinity_content::uuid_text::format(&id));
    let owner = identity.char_id;
    if instances::get(&resources.db, owner, &goal).await?.is_none() { return Err(Error::Missing); }
    let audit = Arc::new(infinity_content::uuid_text::format(request.try_into().map_err(|_| Error::Invalid)?));
    let bounds = periods::bounds(&resources.db, at).await?;
    resources.db.transaction::<_, _, Error, Outbox, _, _, _>(|tx, _| {
        let goal = Arc::clone(&goal); let audit = Arc::clone(&audit);
        Box::pin(async move { business::expire(tx, owner, &goal, &audit, at).await })
    }, |(), outbox| publish(resources, user, owner, at, &bounds, outbox)).await
}
