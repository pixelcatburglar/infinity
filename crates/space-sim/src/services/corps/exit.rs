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
    let receipt = super::super::crimewatch::law::acknowledge(&transaction_world, crate::space::targeting::next_generation(), &scope).await?;
    let attempt = receipt.attempt();
    let post = transaction_world.clone();
    let written = db.transaction(
        |tx, outbox: &mut crate::db::outbox::Outbox| {
            outbox.law_attempt(attempt.clone());
            let attempt = attempt.clone();
            let sde = sde.clone();
            let world = transaction_world.clone();
            Box::pin(async move {
                infinity_social::corps::exit::execute_in(tx, &sde, outbox, expected, target, issuer, stamp, now,
                    || world.is_online(target), || attempt.mark_written()).await
            })
        },
        |value, outbox| std::future::ready({ crate::scheduler::wake(); dispatch_world(value, outbox, &post) }),
    ).await;
    match written {
        Ok((Admission::Ready, Some(school))) => {
            let character = target;
            let intervals = crate::services::crimewatch::law::wars_by_subjects(&db, &[character, school]).await?;
            receipt.rebind(&transaction_world, move |_claim, mut inputs| {
                let rebind = match &inputs.owner {
                    crate::space::combat::law::OwnerKind::Character { character: id, security, .. } if *id == character => {
                        Some((*id, security.clone()))
                    }
                    _ => None,
                };
                if let Some((id, security)) = rebind {
                    inputs.owner = crate::space::combat::law::OwnerKind::Character { character: id, corporation: school, alliance: None, friendly_fire: false, security };
                    inputs.wars = intervals.clone();
                }
                inputs
            }).await;
            Ok(Admission::Ready)
        }
        Ok((admission, _)) => { receipt.restore(&transaction_world).await; Ok(admission) }
        Err(error) => { receipt.prove(&db, &transaction_world).await; Err(error) }
    }
    }).await
}
