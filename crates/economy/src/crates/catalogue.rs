//! Read-only crate previews and current corporation custody authorization.
//! Mirrors crate controller directories using startup metadata and persisted race.
//! Custom directories require complete native choices; physical reachability remains runtime-owned.
use infinity_storage::{Executor, dao::{items::loading::{Item, ItemQuery}, skills::training}};
use infinity_service::{call::{db_err, notify_error, CallError, CallResult}, identity::Identity, inventory::{corporate_custody, may_view_corp_hangar, custody_station}, items::load_items};
use infinity_core::{consts::FLAG_CORP_DELIVERIES, messages::crates as messages};
use infinity_sde::Sde;
use marshal::Value;
async fn race(ex: &(impl Executor + ?Sized), identity: &Identity) -> Result<Option<i32>, CallError> {
    if identity.char_id == 0 { return Ok(None); }
    training::race(ex, identity.char_id).await.map_err(db_err)?
        .map(Some).ok_or_else(super::invalid_source)
}

pub async fn directory(ex: &(impl Executor + ?Sized), sde: &Sde, type_id: i32, custom: bool, identity: &Identity) -> CallResult {
    let definition = sde.crates.get(type_id).ok_or_else(super::invalid_source)?;
    let race_id = race(ex, identity).await?;
    let entries = if custom {
        definition.choices().map(|choices| choices.into_iter().map(|choice| (choice.type_id, choice.quantity)).collect())
    } else {
        definition.preview(false, race_id)
    }.map_err(|_| notify_error(messages::METADATA_UNAVAILABLE))?;
    Ok(Value::list(entries.into_iter().map(|(kind, quantity)| {
        Value::tuple([Value::Int(i64::from(kind)), Value::Int(infinity_service::items::cap_client_quantity(quantity)), Value::None])
    })))
}

pub async fn instance_item(ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, item_id: i64) -> Result<Item, CallError> {
    if identity.char_id == 0 { return Err(super::invalid_source()); }
    let item = load_items(ex, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?
        .into_iter().next().ok_or_else(super::invalid_source)?;
    if let Some((corp, location, flag)) = corporate_custody(ex, Some(sde), item.item_id).await? {
        let station = custody_station(ex, location, flag).await?.ok_or_else(super::invalid_source)?;
        if corp != identity.corp_id || (item.owner_id != corp && item.owner_id != identity.char_id)
            || (flag == FLAG_CORP_DELIVERIES && identity.station_id != Some(location))
            || !may_view_corp_hangar(ex, identity.char_id, corp, station, flag).await? {
            return Err(super::invalid_source());
        }
    } else if item.owner_id != identity.char_id {
        return Err(super::invalid_source());
    }
    Ok(item)
}
