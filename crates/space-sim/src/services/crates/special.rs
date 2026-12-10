//! Docked special reward claims use durable opening entitlements, real inventory
//! creation, shared skill settlement and the runtime's normal transaction/outbox.
//! Mirrors crate controller ClaimFitting/ClaimSkillBundle; unknown IDs fail closed.
use crate::{client::Client, db::outbox::{Outbox, dispatch_client}, services::effects::online::{self, OnlineChanged}};
use infinity_service::{call::{db_err, notify_error, value_positive_id, Call, CallResult, RequestKey}, identity::Identity};
use infinity_core::{messages::crates as text, time::filetime_now};
use infinity_storage::dao::skills::{training as skill_dao, queue};
use infinity_social::skills::{completion, training, formulas, runtime::SkillEvents};
use marshal::Value;

pub(super) async fn claim(c: &mut Client, call: &Call<'_>, fitting: bool) -> CallResult {
    let (source, reward, request) = match (call.args, call.request) {
        ([source, reward], Some(request)) => (value_positive_id(Some(source)), value_positive_id(Some(reward)).and_then(|id| i32::try_from(id).ok()), request),
        _ => return Err(super::invalid_source()),
    };
    let (Some(source), Some(reward)) = (source, reward) else { return Err(super::invalid_source()); };
    let identity = Identity::from_session(&c.session);
    if identity.char_id <= 0 || identity.station_id.is_none() { return Err(super::invalid_source()); }
    let known = if fitting { c.sde.crates.rewards.fittings.contains_key(&reward) } else { c.sde.crates.rewards.skill_bundles.contains_key(&reward) };
    if !known { return Err(notify_error(text::METADATA_UNAVAILABLE)); }
    if fitting {
        let _market = infinity_economy::market::lock().await;
        let db = c.db.clone();
        let sde = c.sde.clone();
        let now = filetime_now();
        db.transaction(move |tx, outbox: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                infinity_economy::crates::special::fitting_in(tx, outbox, &sde, &identity, source, reward, request, now).await?;
                Ok(Value::None)
            })
        }, |value, outbox| std::future::ready(dispatch_client(value, outbox, c))).await
    } else {
        skill_bundle(c, identity, source, reward, request).await
    }
}

async fn skill_bundle(c: &mut Client, identity: Identity, source: i64, reward: i32, request: RequestKey) -> CallResult {
    let character = identity.char_id;
    let fences = online::capture_online_fences(&c.world, &[character]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _market = infinity_economy::market::lock().await;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(&world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = sde.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            infinity_storage::dao::characters::selection::lock_character(tx, character).await.map_err(db_err)?;
            settlement.lock_roots_in(tx).await?;
            settlement.settle_in(tx, outbox).await?;
            let now = filetime_now();
            infinity_economy::crates::special::take_in(tx, &sde, &identity, source, reward, false, request, now).await?;
            let progress = completion::advance_tx(tx, outbox, &sde, character, now).await?;
            training::bank_training_tx(tx, character, now).await?;
            let rows = queue::list(tx, character).await.map_err(db_err)?;
            let active = rows.first().is_some_and(|row| row.start_time.is_some());
            let bundle = sde.crates.rewards.skill_bundles.get(&reward).ok_or_else(|| notify_error(text::METADATA_UNAVAILABLE))?;
            let targets: Vec<_> = bundle.skills.iter().map(|skill| (skill.type_id, skill.level, formulas::sp_for_level(training::skill_type(&sde, skill.type_id).rank, i64::from(skill.level)))).collect();
            let changed = infinity_storage::dao::skills::crate_rewards::grant(tx, character, &targets).await.map_err(db_err)?;
            for skill in &changed {
                infinity_storage::dao::skills::history::append(tx, character, skill.type_id, infinity_social::skills::history::FREE_POINTS_USED, skill.skill_points, now).await.map_err(db_err)?;
            }
            if !changed.is_empty() { outbox.skill_state_changed(character); }
            let current = skill_dao::current(tx, character).await.map_err(db_err)?;
            let entries = rows.into_iter().filter(|row| current.iter().find(|skill| skill.type_id == row.type_id).is_none_or(|skill| row.to_level > skill.level))
                .enumerate().map(|(position, row)| (position as i64, i64::from(row.type_id), i64::from(row.to_level))).collect();
            let affected: Vec<_> = changed.iter().map(|skill| skill.type_id).collect();
            training::save_settled_queue_tx(tx, outbox, &sde, &fences, character, entries, active, true, now, progress, &affected).await?;
            Ok(Value::None)
        })
    }, |value, outbox| std::future::ready({ crate::scheduler::wake(); online::dispatch_changed(value, outbox, c) })).await;
    holds.finish(&db, &world, result, &[]).await
}
