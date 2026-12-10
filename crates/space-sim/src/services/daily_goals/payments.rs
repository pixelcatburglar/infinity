//! Atomic EverMark completion convenience for current ordinary daily goals.
//! The client formula is `completion_convenience/util.py`; payment receipts and
//! natural progress use the daily-goal and shared progress journals respectively.
//! This operation completes but never redeems the goal.
use std::sync::Arc;
use crate::{dao::progress as journal, db::outbox::{self, Outbox}, progress::{self, ApplyError, ApplyOutcome, ClaimMode}};
use infinity_service::identity::Identity;
use infinity_social::daily_goals::{payments::{self as business, TxError, Outcome}, progress::prepare::MAX_PAYMENT_PENDING_DELIVERIES};
use super::{progress::payment::{self, BatchError}, queries, Error, Resources, DAILY_GOALS_NAMESPACE};

impl From<ApplyError> for TxError { fn from(e: ApplyError) -> Self { match e { ApplyError::Reprepare => Self::Stale, ApplyError::Call(e) | ApplyError::Permanent(e) => Self::Domain(e.into()), ApplyError::Terminal => Self::Domain(Error::Unavailable) } } }

/// Replay an original successful receipt before applying present-day restrictions.
pub(crate) async fn pay_for_completion(resources: &Resources, identity: &Identity, user: i64, id: &str, at: i64) -> Result<(), Error> {
    let owner = identity.char_id;
    let id = infinity_content::uuid_text::format(&infinity_content::uuid_text::parse(id, infinity_content::uuid_text::Case::Either).ok_or(Error::Invalid)?);
    loop {
        if business::replay(&resources.db, owner, &id).await? { return Ok(()); }
        if !resources.config.enabled || !resources.config.payments_enabled { return Err(Error::Forbidden); }
        // New payments validate the owner and resolve the goal's retained policy.
        let _goal = queries::read_one(resources, user, owner, &id, at).await?;
        let current = crate::lua::content_policy(DAILY_GOALS_NAMESPACE).map_err(Error::from)?;
        let _admission = crate::lua::admit_content(&current).map_err(Error::from)?;
        let batch = match payment::prepare(resources, user, owner, &id, at).await {
            Ok(batch) => batch, Err(BatchError::Reprepare) => continue, Err(BatchError::Domain(error)) => return Err(error),
        };
        let batch = Arc::new(batch);
        let sde = Arc::clone(&resources.sde);
        let _market = infinity_economy::market::lock().await;
        let result = resources.db.transaction::<_, _, TxError, Outbox, _, _, _>(|tx, outbox| {
            let batch = Arc::clone(&batch);
            let id = id.clone();
            let sde = Arc::clone(&sde);
            let db = resources.db.clone();
            Box::pin(async move {
                let id = &id;
                batch.prelock(tx).await?;
                let mut locked = batch.keys().to_vec();
                locked.sort_by(|a, b| (&a.consumer_key, &a.event_id).cmp(&(&b.consumer_key, &b.event_id)));
                for key in &locked {
                    match journal::lock_delivery(tx, key).await? {
                        journal::DeliveryState::Pending(_) => {}
                        journal::DeliveryState::Applied => return Err(TxError::Stale),
                        journal::DeliveryState::Terminal | journal::DeliveryState::Missing => return Err(TxError::Domain(Error::Unavailable)),
                    }
                }
                let snapshot = journal::pending_for_character(tx, super::progress::registration().consumer_key, owner, (MAX_PAYMENT_PENDING_DELIVERIES + 1) as i64, db.progress_registry().enabled_keys()).await?;
                if snapshot.as_slice() != batch.keys() { return Err(TxError::Stale); }
                let registration = super::progress::registration();
                for plan in batch.plans() {
                    if !matches!(progress::apply_once_tx(tx, outbox, &sde, &registration, plan.key().clone(), Some(plan), ClaimMode::Blocking).await?, ApplyOutcome::Applied) { return Err(TxError::Stale); }
                }
                business::settle(tx, outbox, user, owner, id, batch.target(), batch.bonus_id(), batch.bonus_progress(), batch.omega_required(), batch.paid().map(|change| &change.0), at).await
            })
        }, |value, outbox| {
            if let Err(error) = outbox::dispatch_world((), outbox, &resources.world) { tracing::warn!(target: "infinity_server::services::daily_goals::payments", ?error, "daily payment post-commit dispatch failed"); }
            std::future::ready(Ok(value))
        }).await;
        match result { Ok(Outcome::Paid) => return Ok(()), Ok(Outcome::Natural) => return Err(Error::Forbidden), Err(TxError::Stale) => continue, Err(TxError::Domain(error)) => return Err(error) }
    }
}

