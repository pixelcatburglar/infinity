//! Deterministic period assignment using retained daily content.
//! Daily client periods are persisted in game daily-goal tables.
//! Progress and reward settlement are separate operations.
use std::sync::Arc;
use crate::{db::outbox::{self, Outbox}, lua};
use infinity_social::daily_goals::assignment as business;
use super::{activation, queries, wire, Error, Resources, DAILY_GOALS_NAMESPACE};

pub(crate) async fn ensure_at(resources: &Resources, user: i64, character: i64, at: i64, notify_current: bool) -> Result<business::EnsureOutcome<lua::content::PinnedPolicy>, Error> {
    let initial = business::existing::<lua::content::PinnedPolicy>(&resources.db, user, character, at).await?;
    let business::EnsureOutcome { bounds, day, month, .. } = initial;
    if !resources.config.enabled { return Ok(business::EnsureOutcome { bounds, day, month, created: false, current: None, pins: Default::default() }); }
    if day.is_some() && month.is_some() { return Ok(business::EnsureOutcome { bounds, day, month, created: false, current: None, pins: Default::default() }); }
    let _admission = if notify_current {
        let current = lua::content_policy(DAILY_GOALS_NAMESPACE).map_err(Error::from)?;
        Some(lua::admit_content(&current).map_err(Error::from)?)
    } else { None };
    let mut history = activation::load(resources);
    let mut prepared = Vec::new();
    for (missing, kind, start, end) in [(day.is_none(), "day", bounds.day_start, bounds.day_end), (month.is_none(), "month", bounds.month_start, bounds.month_end)] {
        if missing {
            if let Some(token) = activation::resolve(resources, &mut history, kind, start, end)? { prepared.push(business::prepare(&resources.sde, token.policy(), token.kind(), token.start(), token.end(), character, at, 0)?); }
        }
    }
    prepared.sort_by(|a,b| (a.period.character_id, &a.period.kind, a.period.period_start).cmp(&(b.period.character_id, &b.period.kind, b.period.period_start)));
    if prepared.is_empty() { return Ok(business::EnsureOutcome { bounds, day, month, created: false, current: None, pins: Default::default() }); }
    let prepared = Arc::new(prepared);
    let transaction_prepared = Arc::clone(&prepared);
    resources.db.transaction::<_, _, Error, Outbox, _, _, _>(|tx, _outbox| {
        let day = day.clone();
        let month = month.clone();
        let bounds = bounds.clone();
        let prepared = Arc::clone(&transaction_prepared);
        Box::pin(async move { business::persist(tx, character, bounds, day, month, &prepared).await })
    }, |mut outcome, mut outbox| async move {
        if notify_current { business::winning_pins(&mut outcome, &prepared); }
        if outcome.created && notify_current {
            let views = queries::load_current_authorized(resources, user, character, at, &outcome.bounds, std::mem::take(&mut outcome.pins)).await?;
            outbox.notify_gateway(wire::current_notice(character, &views)?);
            outcome.current = Some(views);
        }
        outbox::dispatch_world(outcome, outbox, &resources.world).map_err(Error::from)
    }).await
}

#[cfg(all(test, feature = "tests-content"))] mod tests;

impl business::Assignments for crate::space::World {
    type Pin = lua::content::PinnedPolicy;
    type Resources = Resources;
    async fn ensure_at(resources: &Resources, user: i64, character: i64, at: i64, notify: bool) -> Result<business::EnsureOutcome<Self::Pin>, Error> {
        ensure_at(resources, user, character, at, notify).await
    }
}
