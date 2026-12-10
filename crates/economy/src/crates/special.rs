//! Authored fitting metadata and atomic special reward claims for crate controllers.
//! Native crate references authorize the server catalogue. Durable entitlements and
//! transport receipts are consumed with the assets, never by a second RPC fallback.
use infinity_core::{consts::{FLAG_CARGO, FLAG_HANGAR, IX_LOCATION_ID}, messages::crates as text};
use infinity_service::{call::{db_err, notify_error, value_positive_id, Call, CallError, CallResult, RequestKey}, identity::Identity, items::{load_items, item_row}, outbox::Notifications};
use infinity_storage::{Executor, dao::items::{crates as receipts, creation, transfers, loading::ItemQuery}};
use infinity_sde::Sde;
use marshal::Value;

pub fn metadata(sde: &Sde, call: &Call<'_>, fitting: bool) -> CallResult {
    let id = match call.args {
        [id] => value_positive_id(Some(id)).and_then(|id| i32::try_from(id).ok()),
        _ => None,
    }.ok_or_else(|| notify_error(text::METADATA_UNAVAILABLE))?;
    if fitting {
        let fit = sde.crates.rewards.fittings.get(&id).ok_or_else(|| notify_error(text::METADATA_UNAVAILABLE))?;
        Ok(Value::tuple([Value::str(&fit.name), Value::str(&fit.icon), Value::Int(i64::from(fit.ship_type_id)), fit.insurance.as_ref().map_or(Value::None, Value::str)]))
    } else {
        let bundle = sde.crates.rewards.skill_bundles.get(&id).ok_or_else(|| notify_error(text::METADATA_UNAVAILABLE))?;
        Ok(Value::tuple([Value::str(&bundle.name), Value::str(&bundle.icon)]))
    }
}

/// Called after boundary validation, within the grant transaction.
pub async fn take_in(ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, source: i64, reward: i32, fitting: bool, request: RequestKey, now: i64) -> Result<(), CallError> {
    let station = identity.station_id.ok_or_else(super::invalid_source)?;
    let kind = if fitting { "fitting" } else { "skill" };
    if !receipts::record_special_claim(ex, identity.char_id, request.session_id, request.call_id, source, kind, i64::from(reward), now).await.map_err(db_err)? {
        return Err(super::invalid_source());
    }
    let crate_type = receipts::take_special(ex, source, identity.char_id, station, kind, i64::from(reward), now).await.map_err(db_err)?.ok_or_else(super::invalid_source)?;
    let (fittings, bundle) = sde.crates.get(crate_type).and_then(|definition| definition.special_rewards()).ok_or_else(super::invalid_source)?;
    if !(if fitting { fittings.contains(&reward) } else { bundle == Some(reward) }) { return Err(super::invalid_source()); }
    Ok(())
}

pub async fn fitting_in(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, sde: &Sde, identity: &Identity, source: i64, reward: i32, request: RequestKey, now: i64) -> Result<(), CallError> {
    let fit = sde.crates.rewards.fittings.get(&reward).ok_or_else(|| notify_error(text::METADATA_UNAVAILABLE))?;
    take_in(ex, sde, identity, source, reward, true, request, now).await?;
    let station = identity.station_id.ok_or_else(super::invalid_source)?;
    let ship = creation::rookie_ship(ex, fit.ship_type_id, identity.char_id, station, FLAG_HANGAR).await.map_err(db_err)?;
    infinity_storage::dao::items::ship_assembly::begin_new(ex, &[ship]).await.map_err(db_err)?;
    let modules: Vec<_> = fit.modules.iter().map(|module| (module.type_id, module.flag, 1)).collect();
    creation::fitted_items(ex, ship, identity.char_id, &modules).await.map_err(db_err)?;
    for cargo in &fit.cargo {
        transfers::insert(ex, cargo.type_id, identity.char_id, ship, FLAG_CARGO, cargo.quantity).await.map_err(db_err)?;
    }
    let mut rows = load_items(ex, sde, ItemQuery::IdOrLocationExceptFlag(ship, FLAG_HANGAR)).await.map_err(db_err)?;
    rows.sort_unstable_by_key(|item| item.item_id);
    for item in rows {
        outbox.notify_client("OnItemChange", vec![item_row(&item), Value::Dict(vec![(Value::Int(IX_LOCATION_ID), Value::Int(0))]), Value::None]);
    }
    if let Some(package) = &fit.insurance {
        crate::insurance::issue_reward_in(ex, outbox, ship, identity.char_id, fit.ship_type_id, package, now).await?;
    }
    Ok(())
}
