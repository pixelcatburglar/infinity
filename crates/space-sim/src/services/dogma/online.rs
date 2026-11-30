//! GM online operations for fitted modules, using the shared online policy.
//! `eve/client/script/environment/godma.py` consumes the resulting effect changes.
//! Reads game items and dogma attributes and SDE type and effect data.
//! Does not online items outside the fitted modules accepted by the online policy.
use crate::client::Client;
use infinity_service::call::{db_err, CallError};
use infinity_service::identity::Identity;
use infinity_service::items::load_items;
use infinity_storage::dao::items::loading::ItemQuery;
use infinity_core::consts::dogma::EFFECT_ONLINE;

/// Set fitted modules online and notify the controlling client after commit.
pub(in crate::services) async fn gm_online(c: &mut Client, ship: i64) -> Result<usize, CallError> {
    use crate::services::effects::online::{dispatch_changed, online_loaded_many, reconcile_from_fit, OnlineChanged, OnlinePolicy};
    use crate::db::outbox::Outbox;
    let policy = OnlinePolicy::from_identity(&Identity::from_session(&c.session), c.notify_tx.clone())?;
    let fences = crate::services::effects::online::capture_online_fences(&c.world, &[policy.owner]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm(&c.world, &fences.membership(ship).map(|(system, _)| (system, ship)).into_iter().collect::<Vec<_>>(), infinity_service::call::notify_error(infinity_core::messages::fitting::CHARGES_SETTLING)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ship_lock = if fences.membership(ship).is_some() {
        Some(c.world.lock_ship(ship).await)
    } else { None };
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&c.world, armed, infinity_service::call::notify_error(infinity_core::messages::fitting::CHARGES_SETTLING)).await?;
    let settle = holds.settlement();
    let db = c.db.clone();
    let sde = c.sde.clone();
    holds.may_execute();
    let result = db.transaction(
        move |tx, outbox: &mut Outbox<OnlineChanged>| {
            let sde = sde.clone();
            let policy = policy.clone();
            let settle = settle.clone();
            let fences = fences.clone();
            Box::pin(async move {
                if !infinity_storage::dao::items::ship::lock_reload_ship(tx, ship).await.map_err(db_err)? {
                    return Err(infinity_service::call::notify_error(infinity_core::messages::gm::GM_ITEM_NOT_FOUND));
                }
                let hull = load_items(tx, &sde, ItemQuery::Id(ship)).await.map_err(db_err)?.into_iter().next()
                    .filter(|item| item.owner_id == policy.owner && item.category_id == i64::from(infinity_core::consts::CATEGORY_SHIP))
                    .ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::gm::GM_ITEM_NOT_FOUND))?;
                settle.settle_in(tx, outbox).await?;
                let mut fitted = load_items(tx, &sde, ItemQuery::LocationOwner(ship, policy.owner)).await.map_err(db_err)?;
                fitted.sort_unstable_by_key(|item| item.item_id);
                let mut count = 0;
                let mut before = None;
                let mut fit = None;
                let mut accepted = Vec::new();
                let modules = infinity_storage::dao::items::fit::modules(tx, ship).await.map_err(db_err)?;
                for item in fitted.iter().filter(|item| item.category_id == i64::from(infinity_core::consts::CATEGORY_MODULE)
                    && item.singleton && infinity_service::inventory::is_fitting_flag(item.flag_id)
                    && crate::services::effects::lifecycle::has_effect(sde.types.effects(item.type_id), EFFECT_ONLINE as i32)) {
                    if before.is_none() {
                        crate::services::ship_stance::state::ensure_initialized_tx(tx, &sde, outbox, &hull).await?;
                        before = Some(crate::services::effects::online::fitting::capture(tx, &sde, &fences, policy.owner, ship).await?);
                        fit = Some(crate::services::fit::Fit::load(tx, sde.clone(), policy.owner, ship).await?);
                    }
                    if let Some(fit) = fit.as_mut() {
                        crate::services::effects::online::validate_online_subject(&sde, &policy, &hull, item, fit)?;
                        if fit.dogma.module_state(item.item_id).is_some_and(|state| state.0) { continue; }
                        crate::services::effects::fitting::validate_online_loaded(fit, &sde, &modules, item.item_id)?;
                        accepted.push(item);
                        count += 1;
                    }
                }
                if let (Some(before), Some(fit)) = (before, fit) {
                    online_loaded_many(tx, &policy, outbox, &fences, &hull, &accepted).await?;
                    let final_fit = reconcile_from_fit(tx, &sde, outbox, &fences, policy.owner, ship, fit).await?;
                    crate::services::effects::online::fitting::finish(tx, before, final_fit, outbox).await?;
                }
                Ok(count)
            })
        },
        |count, outbox| { let c = &*c; async move { dispatch_changed(count, outbox, c) } },
    ).await;
    holds.finish(&db, &c.world, result, &[]).await
}
