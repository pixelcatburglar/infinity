//! Transactional clone changes reuse the skill timeline, loaded hull settlement,
//! and online fitting outbox. No polling or alternate skill state is introduced.
//! Authority and audit are owned by social subscriptions; payments are unsupported.
use std::sync::Arc;
use infinity_service::call::CallError;
use infinity_storage::dao::accounts::subscriptions as dao;
use infinity_social::{skills::{completion, training}, subscriptions::{management, deadlines}};
use crate::{db::{Db, outbox::Outbox}, services::effects::online::{self, OnlineChanged}, space::World};

#[derive(Clone, Copy)]
pub(super) enum Change {
    Grant { actor: i64, grade: i16, duration: Option<i64>, grace_secs: i64 },
    Expire(deadlines::Payload),
}

pub(super) async fn apply(db: &Db, world: &Arc<World>, user: i64, now: i64, change: Change) -> Result<bool, CallError> {
    let characters = Arc::new(dao::characters(db, user).await?);
    let fences = online::capture_online_fences(world, &characters).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(world, &fences).await?;
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let characters = Arc::clone(&characters);
        let settlement = settlement.clone();
        let fences = fences.clone();
        let sde = world.sde().clone();
        Box::pin(async move {
            let before = dao::lock_opt(tx, user).await?.ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::subscriptions::ACCOUNT_NOT_FOUND))?;
            if let Change::Expire(payload) = change {
                if before.revision != payload.revision || before.grade != infinity_service::subscriptions::OMEGA || before.omega_until.is_none() || before.grace_until != Some(payload.deadline) || now < payload.deadline {
                    return deadlines::expire_tx(tx, outbox, payload, now).await;
                }
            }
            for &character in characters.iter() { infinity_storage::dao::characters::selection::lock_character(tx, character).await?; }
            settlement.lock_roots_in(tx).await?;
            settlement.settle_in(tx, outbox).await?;
            let mut progress = Vec::with_capacity(characters.len());
            for &character in characters.iter() {
                let advanced = completion::advance_tx(tx, outbox, &sde, character, now).await?;
                training::bank_training_tx(tx, character, now).await?;
                progress.push((character, advanced));
            }
            let changed = match change {
                Change::Grant { actor, grade, duration, grace_secs } => management::grant_tx(tx, outbox, actor, user, grade, duration, grace_secs, now).await?,
                Change::Expire(payload) => deadlines::expire_tx(tx, outbox, payload, now).await?,
            };
            // Renewal must replace the actor's captured grace deadline even
            // when both effective grades are Omega.
            let refresh = changed || before.grace_until.is_some() || matches!(change, Change::Grant { duration: Some(_), .. });
            for (character, advanced) in progress {
                if refresh { training::grade_changed_tx(tx, outbox, &sde, &fences, character, now, advanced).await?; }
                else { completion::finish_tx(tx, outbox, &sde, &fences, character, now, &advanced, &[]).await?; }
            }
            Ok(changed)
        })
    }, |value, outbox| std::future::ready({
        let result = online::dispatch_changed_world(value, outbox, world);
        crate::scheduler::wake();
        result
    })).await;
    holds.finish(db, world, result, &[]).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
