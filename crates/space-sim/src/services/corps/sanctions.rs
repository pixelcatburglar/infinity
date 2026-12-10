//! Sanction runtime bridge: owned law acknowledgement, publication and real World observation.
//! All vote decisions and guarded business writes are owned by infinity-social.
use super::*;
use infinity_storage::dao::corporations::{sanctions as dao, votes as vote_dao};
use infinity_social::corps::{sanctions as business, vote_request};
use infinity_service::identity::Identity;
use infinity_storage::jobs::Job;
use crate::scheduler;
use std::{future::Future, pin::Pin};
fn invalid() -> CallError { notify_error(messages::corporations::VOTE_INVALID) }

/// `voteManager.ActivateSanctionedAction`: execute a decided action as the
/// corporation's current active CEO inside `expires`. A replayed activation on an
/// already-executed action is a no-op; an expired or unauthorized one is refused.
pub(crate) async fn activate(identity: &Identity, db: &Db, world: &World, sde: &Arc<infinity_sde::Sde>, case_id: i64) -> Result<(), CallError> {
    let actor = identity.char_id;
    let transaction_world = world.shared().ok_or_else(|| CallError::Internal(anyhow::anyhow!("world unavailable during sanctioned action")))?;
    let sde = Arc::clone(sde);
    let db = db.clone();
    // The market guard, the single business transaction and the law
    // publication are owned here; a dropped caller cannot split them.
    super::super::crimewatch::law::owned(async move {
    loop {
    let prepared = vote_dao::case(&db, case_id).await.map_err(db_err)?.ok_or_else(invalid)?;
    let kick_target = if prepared.vote_type == vote_request::VOTE_KICK {
        let action = dao::get(&db, case_id).await.map_err(db_err)?.ok_or_else(invalid)?;
        Some(business::winning_option(&db, case_id, action.option_id).await?.parameter.ok_or_else(invalid)?)
    } else { None };
    let resources = if kick_target.is_some() { Some(crate::services::projects::Resources::from_world(&transaction_world).map_err(CallError::from)?) } else { None };
    let departure = if let Some(target) = kick_target {
        match crate::services::projects::departure::Prepared::prepare(resources.as_ref().ok_or_else(invalid)?, prepared.corporation_id, &[target]).await {
            Ok(value) => Some(Arc::new(value)),
            Err(crate::services::projects::Error::Conflict) => continue,
            Err(error) => return Err(error.into()),
        }
    } else { None };
    let _market = infinity_economy::market::lock().await;
    let receipt = match kick_target {
        Some(target) => {
            let scope = crate::space::combat::law::LawScope {
                characters: vec![actor, target], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
            };
            let receipt = super::super::crimewatch::law::acknowledge(&transaction_world, crate::space::targeting::next_generation(), &scope).await?;
            Some(receipt)
        }
        None => None,
    };
    let attempt = receipt.as_ref().map(|receipt| receipt.attempt());
    let post = Arc::clone(&transaction_world);
    let written = db.transaction::<_, _, crate::services::projects::Error, Outbox, _, _, _>(|tx, outbox| {
        if let Some(attempt) = &attempt { outbox.law_attempt(attempt.clone()); }
        let attempt = attempt.clone();
        let world = Arc::clone(&transaction_world);
        let sde = Arc::clone(&sde);
        let departure = departure.clone();
        let resources = resources.clone();
        Box::pin(async move {
            if let Some(departure) = &departure {
                let target = kick_target.ok_or_else(invalid)?;
                departure.prelock(tx, &[actor, target]).await?;
            }
            business::activate_in(tx, &sde, outbox, actor, case_id, kick_target,
                |target| world.is_online(target),
                || { if let Some(attempt) = &attempt { attempt.mark_written(); } },
                move |tx, outbox| Box::pin(async move {
                    let departure = departure.ok_or_else(invalid)?;
                    let resources = resources.ok_or_else(invalid)?;
                    departure.settle(tx, outbox, &resources, None).await
                })).await
        })
    }, |value, outbox| std::future::ready({
        if let Err(error) = dispatch_world((), outbox, &post) { tracing::warn!(?error, "committed sanctioned action publication failed"); }
        scheduler::wake();
        Ok(value)
    })).await;
    if matches!(&written, Err(crate::services::projects::Error::Conflict)) {
        if let Some(receipt) = receipt { receipt.restore(&transaction_world).await; }
        drop(_market);
        continue;
    }
    drop(_market);
    let written = written.map_err(CallError::from);
    let Some(receipt) = receipt else { return written.map(|_| ()); };
    return match written {
        Ok(Some(school)) => {
            let target = kick_target.ok_or_else(invalid)?;
            let intervals = crate::services::crimewatch::law::wars_by_subjects(&db, &[target, school]).await?;
            receipt.rebind(&transaction_world, move |_claim, mut inputs| {
                let rebind = match &inputs.owner {
                    crate::space::combat::law::OwnerKind::Character { character, security, .. } if *character == target => {
                        Some((*character, security.clone()))
                    }
                    _ => None,
                };
                if let Some((character, security)) = rebind {
                    inputs.owner = crate::space::combat::law::OwnerKind::Character { character, corporation: school, alliance: None, friendly_fire: Default::default(), security };
                    inputs.wars = intervals.clone();
                }
                inputs
            }).await;
            Ok(())
        }
        Ok(None) => { receipt.restore(&transaction_world).await; Ok(()) }
        Err(error) => { receipt.prove(&db, &transaction_world).await; Err(error) }
    };
    }
    }).await
}

/// Seed close-time action expiry jobs for every unacted, unexpired action at boot;
/// dead jobs are revived, live ones keep their lease.
pub(crate) async fn seed(db: &Db) -> Result<(), CallError> {
    let _market = infinity_economy::market::lock().await;
    let now = filetime_now();
    db.transaction(|tx, _: &mut Outbox| Box::pin(async move {
        business::seed_in(tx, now).await
    }), |value, _: Outbox| std::future::ready({ scheduler::wake(); Ok(value) })).await
}

pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let case_id: i64 = serde_json::from_str(&job.payload)?;
        let _market = infinity_economy::market::lock().await;
        let sde = Arc::clone(world.sde());
        db.transaction(|tx, outbox: &mut Outbox| {
            let sde = Arc::clone(&sde);
            Box::pin(async move {
                business::expire_in(tx, &sde, outbox, case_id).await
            })
        }, |value, outbox| std::future::ready(dispatch_world(value, outbox, &world))).await.map_err(|error| match error {
            CallError::Internal(error) => error,
            CallError::User { msg, .. } => anyhow::anyhow!("sanction expiry refused: {msg}"),
        })
    })
}
