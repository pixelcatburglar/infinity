//! Carrier identity and resource admission for fighter tube operations.
//! The caller supplies the existing Identity; the session character must be
//! the selected pilot of a real docked or in-space hull. The effective Fit
//! supplies the tube layout, and a hull without complete fighter dogma is
//! refused rather than given a default layout.
use std::sync::Arc;

use infinity_storage::dao::characters::selection;
use infinity_storage::dao::items::loading::ItemQuery;
use crate::db::Db;
use infinity_sde::Sde;
use crate::services::{fit::{Fit, fighters::{carrier_tubes, bay_capacity, CarrierTubes}}}; use infinity_service::call::{db_err, notify_error, CallError};
use infinity_service::identity::Identity;
use infinity_service::items::load_items;
use infinity_core::consts::CATEGORY_SHIP;

pub(crate) struct Carrier {
    pub owner: i64,
    pub ship: i64,
    pub system: i64,
    pub tubes: CarrierTubes,
    pub fit: Fit,
}

fn refuse() -> CallError { notify_error(infinity_core::messages::fighters::UNAVAILABLE) }

/// The selected own hull at its authoritative location, without loading a Fit.
/// Used by the read-only fighter snapshot; a hull without fighter dogma is a
/// real empty answer, not a refusal.
pub(crate) struct SelectedHull { pub owner: i64, pub ship: i64, pub system: i64 }

pub(crate) async fn selected_hull(db: &Db, sde: &Arc<Sde>, identity: &Identity) -> Result<SelectedHull, CallError> {
    if identity.char_id <= 0 { return Err(refuse()); }
    let location = infinity_storage::dao::characters::ship::current(db, identity.char_id).await.map_err(db_err)?.ok_or_else(refuse)?;
    let system = location.system.filter(|system| *system > 0).ok_or_else(refuse)?;
    if location.station != identity.station_id || identity.system_id.is_some_and(|session_system| session_system != system)
        || (identity.station_id.is_none() && identity.system_id != Some(system)) { return Err(refuse()); }
    let Some(ship) = identity.ship_id.filter(|ship| *ship > 0) else { return Err(refuse()); };
    if location.ship != Some(ship) { return Err(refuse()); }
    let owner = identity.char_id;
    if selection::ship_id(db, owner).await.map_err(db_err)? != Some(ship) { return Err(refuse()); }
    let hull = load_items(db, sde.as_ref(), ItemQuery::Id(ship)).await.map_err(db_err)?
        .into_iter().next().ok_or_else(refuse)?;
    let place = match identity.station_id { Some(station) if station > 0 => station, Some(_) => return Err(refuse()), None => system };
    if hull.owner_id != owner || hull.location_id != place || hull.category_id != i64::from(CATEGORY_SHIP) || !hull.singleton || hull.quantity != 1 { return Err(refuse()); }
    Ok(SelectedHull { owner, ship, system })
}

/// Admit the caller's own selected hull at its authoritative location.
pub(crate) async fn carrier(db: &Db, sde: &Arc<Sde>, identity: &Identity) -> Result<Carrier, CallError> {
    let SelectedHull { owner, ship, system, .. } = selected_hull(db, sde, identity).await?;
    let fit = Fit::load(db, sde.clone(), owner, ship).await?;
    let tubes = carrier_tubes(sde.as_ref(), &fit.dogma).ok_or_else(refuse)?;
    bay_capacity(sde.as_ref(), &fit.dogma).ok_or_else(refuse)?;
    Ok(Carrier { owner, ship, system, tubes, fit })
}
