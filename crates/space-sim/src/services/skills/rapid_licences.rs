//! Five-position rapid-licence RPC and connection-local preview lifecycle.
//! Mirrors skillsvc.py HandleSkillRapidLicences and invItemFunctions.py's
//! per-stack preview/confirmation loops. Social reads game items, skills and
//! subscriptions and atomically grants skills; this adapter settles live holds.
//! Preview is disposable memory only; activation never trusts preview authority.
use crate::{client::Client, db::outbox::Outbox, services::effects::online::{self, OnlineChanged}};
use infinity_core::time::filetime_now;
use infinity_service::{call::{Call, CallResult}, identity::Identity};
use infinity_social::skills::{rapid_licences, trading::refusal};
use marshal::Value;

pub(super) async fn handle(c: &mut Client, call: &Call<'_>) -> CallResult {
    let parsed = match (call.args, call.kwargs) {
        ([Value::Int(item), Value::Int(licence), Value::Bool(first), Value::Bool(last), Value::Bool(active)], kwargs)
            if matches!(kwargs, Value::None) || matches!(kwargs, Value::Dict(pairs) if pairs.is_empty()) =>
                i32::try_from(*licence).ok().filter(|id| *id > 0 && *item > 0)
                    .map(|licence| (*item, licence, *first, *last, *active)),
        _ => None,
    };
    let Some((item, licence, first, last, active)) = parsed else {
        c.rapid_licence_preview = None;
        return Err(refusal());
    };
    let identity = Identity::from_session(&c.session);
    if active {
        c.rapid_licence_preview = None;
        return activate(c, &identity, item, licence).await;
    }
    if first {
        c.rapid_licence_preview = None;
        c.rapid_licence_preview = Some(rapid_licences::snapshot(
            &c.db, &c.sde, &identity, c.login.user_id, item, licence, filetime_now(),
        ).await?);
    }
    rapid_licences::advance(&c.sde, &mut c.rapid_licence_preview, item, licence, last)
        .map(|result| result.value())
}

async fn activate(c: &mut Client, identity: &Identity, item: i64, licence: i32) -> CallResult {
    let now = filetime_now();
    let identity = *identity;
    let character = identity.char_id;
    let user = c.login.user_id;
    let fences = online::capture_online_fences(&c.world, &[character]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _lock = infinity_economy::market::lock().await;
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
            super::completion::settle_fitting_tx(tx, outbox, character, &settlement).await?;
            let result = rapid_licences::apply_tx(tx, outbox, &sde, &fences,
                &identity, user, item, licence, now).await?;
            if result.cargo_changed { settlement.refresh_cargo_on_commit(outbox); }
            Ok(result.value())
        })
    }, |value, outbox| std::future::ready({
        crate::scheduler::wake();
        online::dispatch_changed(value, outbox, c)
    })).await;
    holds.finish(&db, &world, result, &[]).await
}

#[cfg(all(test, feature = "tests-skills"))]
mod tests;
