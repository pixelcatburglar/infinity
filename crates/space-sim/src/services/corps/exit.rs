//! Shared voluntary-exit and director-kick admission.
//! The client calls these rules through corpRegistry; durable intents are handled by pending_kicks.
use super::*;
use crate::{db::{Db, outbox::dispatch_world}, space::World};
use infinity_social::corps::exit::Admission;
use infinity_sde::Sde;
use infinity_core::time::filetime_now;
use std::sync::Arc;
pub(super) async fn execute(
    db: &Db, sde: &Arc<Sde>, world: &World, expected: i64, target: i64, issuer: i64, stamp: Option<i64>,
) -> Result<Admission, CallError> {
    let sde = sde.clone();
    let transaction_world = world.shared().ok_or_else(|| CallError::Internal(anyhow::anyhow!("world unavailable during corporation exit")))?;
    let now = filetime_now();
    let scope = crate::space::combat::law::LawScope {
        characters: vec![target], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
    };
    let db = db.clone();
    // The membership transition and its law publication are owned here; a
    // cancelled caller cannot abandon an acknowledged exit.
    super::super::crimewatch::law::owned(async move {
    let resources = crate::services::projects::Resources::from_world(&transaction_world).map_err(CallError::from)?;
    loop {
    let prepared = match crate::services::projects::departure::Prepared::prepare(&resources, expected, &[target]).await {
        Ok(prepared) => Arc::new(prepared),
        Err(crate::services::projects::Error::Conflict) => continue,
        Err(error) => return Err(CallError::from(error)),
    };
    let _market = infinity_economy::market::lock().await;
    let receipt = super::super::crimewatch::law::acknowledge(&transaction_world, crate::space::targeting::next_generation(), &scope).await?;
    let attempt = receipt.attempt();
    let post = transaction_world.clone();
    let result = db.transaction::<_, _, crate::services::projects::Error, crate::db::outbox::Outbox, _, _, _>(
        |tx, outbox| {
            outbox.law_attempt(attempt.clone());
            let attempt = attempt.clone();
            let sde = sde.clone();
            let world = transaction_world.clone();
            let prepared = Arc::clone(&prepared);
            let resources = resources.clone();
            Box::pin(async move {
                prepared.prelock(tx, &[issuer, target]).await?;
                infinity_social::corps::exit::execute_in(tx, &sde, outbox, expected, target, issuer, stamp, now,
                    || world.is_online(target), || attempt.mark_written(),
                    move |tx, outbox| Box::pin(async move { prepared.settle(tx, outbox, &resources, None).await })).await
            })
        },
        |value, outbox| std::future::ready({
            crate::scheduler::wake();
            if let Err(error) = dispatch_world((), outbox, &post) { tracing::warn!(?error, "committed corporation exit publication failed"); }
            Ok(value)
        }),
    ).await;
    match result {
        Err(crate::services::projects::Error::Conflict) => {
            receipt.restore(&transaction_world).await;
            drop(_market);
            continue;
        }
        Ok((Admission::Ready, Some(school))) => {
            drop(_market);
            let character = target;
            let intervals = crate::services::crimewatch::law::wars_by_subjects(&db, &[character, school]).await?;
            receipt.rebind(&transaction_world, move |_claim, mut inputs| {
                if let crate::space::combat::law::OwnerKind::Character { character: id, security, .. } = &inputs.owner {
                    if *id == character {
                        inputs.owner = crate::space::combat::law::OwnerKind::Character { character, corporation: school, alliance: None, friendly_fire: Default::default(), security: security.clone() };
                        inputs.wars = intervals.clone();
                    }
                }
                inputs
            }).await;
            return Ok(Admission::Ready);
        }
        Ok((admission, _)) => { drop(_market); receipt.restore(&transaction_world).await; return Ok(admission); }
        Err(error) => { drop(_market); receipt.prove(&db, &transaction_world).await; return Err(error.into()); }
    }
    }
    }).await
}
