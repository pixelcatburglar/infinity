//! Shared inventory flag policy, persisted corporation custody and station authority.
//! Custody uses item ancestry, office leases and member roles, never live actor state.
//! Office project deposits share the Deliveries query/take roles, not deposit rights.
use infinity_core::consts::{CORP_HANGAR_DIVISIONS, FLAG_CAPSULEER_DELIVERIES, FLAG_CORP_DELIVERIES, FLAG_CORP_GOAL_DELIVERIES, FLAG_CORP_SAG1, ROLE_DELIVERIES_TAKE, ROLE_DELIVERIES_VIEW, ROLE_HANGAR_CAN_QUERY_1, ROLE_HANGAR_CAN_TAKE_1};
use infinity_storage::{Executor, dao::items::loading::Item};
use infinity_sde::Sde;
use crate::call::{db_err, CallError};

/// Holds whose stack quantities participate in resident recurring fuel debits.
pub const CYCLE_CARGO_FLAGS: [i32; 3] = [
    infinity_core::consts::FLAG_CARGO,
    infinity_core::consts::FLAG_SPECIALIZED_FUEL_BAY,
    infinity_core::consts::FLAG_COLONY_RESOURCES_HOLD,
];

pub fn is_cycle_cargo_flag(flag: i32) -> bool { CYCLE_CARGO_FLAGS.contains(&flag) }

/// Fitting slot flags: low, medium, high, rig and subsystem slots.
pub fn is_fitting_flag(flag: i32) -> bool {
    use infinity_core::consts::{FLAG_FITTING_FIRST, FLAG_FITTING_LAST, FLAG_RIG_FIRST, FLAG_RIG_LAST, FLAG_SUBSYSTEM_FIRST, FLAG_SUBSYSTEM_LAST};
    (FLAG_FITTING_FIRST..=FLAG_FITTING_LAST).contains(&flag) || (FLAG_RIG_FIRST..=FLAG_RIG_LAST).contains(&flag) || (FLAG_SUBSYSTEM_FIRST..=FLAG_SUBSYSTEM_LAST).contains(&flag)
}

pub fn corp_hangar_role(flag: i32, take: bool) -> Option<i64> {
    if matches!(flag, FLAG_CORP_DELIVERIES | FLAG_CORP_GOAL_DELIVERIES | FLAG_CAPSULEER_DELIVERIES) {
        Some(if take { ROLE_DELIVERIES_TAKE } else { ROLE_DELIVERIES_VIEW })
    } else if (FLAG_CORP_SAG1..FLAG_CORP_SAG1 + CORP_HANGAR_DIVISIONS).contains(&flag) {
        let base = if take { ROLE_HANGAR_CAN_TAKE_1 } else { ROLE_HANGAR_CAN_QUERY_1 };
        Some(base << (flag - FLAG_CORP_SAG1))
    } else {
        None
    }
}

pub async fn may_view_corp_hangar(ex: &(impl Executor + ?Sized), char_id: i64, corp_id: i64, station: i64, flag: i32) -> Result<bool, CallError> {
    match corp_hangar_role(flag, false) {
        Some(role) => crate::corporation::has_at(ex, char_id, corp_id, station, role).await,
        None => Ok(false),
    }
}

pub async fn may_take_corp_hangar(ex: &(impl Executor + ?Sized), char_id: i64, corp_id: i64, station: i64, flag: i32) -> Result<bool, CallError> {
    match corp_hangar_role(flag, true) {
        Some(role) => crate::corporation::has_at(ex, char_id, corp_id, station, role).await,
        None => Ok(false),
    }
}

/// Resolve the office division or station Deliveries governing an item's ancestry.
/// Office custody is state-independent identity: an inactive lease still returns
/// the recognized (corporation, office, flag) so callers can deny rather than
/// fall through to a personal-container rule.
pub async fn corporate_custody(ex: &(impl Executor + ?Sized), sde: Option<&Sde>, id: i64) -> Result<Option<(i64, i64, i32)>, CallError> {
    let rows = infinity_storage::dao::items::deliveries::ancestry_many(ex, &[id]).await.map_err(db_err)?;
    for row in &rows {
        if let Some(office) = &row.office {
            // Custody binds the office item and the division flag of its direct
            // child on this chain.
            let flag = rows.iter().find(|child| child.ancestor.location_id == row.ancestor.item_id)
                .map(|child| child.ancestor.flag_id).unwrap_or(row.ancestor.flag_id);
            return Ok(Some((office.corporation_id, row.ancestor.item_id, flag)));
        }
        if matches!(row.ancestor.flag_id, FLAG_CORP_DELIVERIES | FLAG_CAPSULEER_DELIVERIES) && sde.is_none_or(|sde| sde.map.station(row.ancestor.location_id).is_some())
            && crate::corporation::is_player_corp(row.ancestor.owner_id) {
            return Ok(Some((row.ancestor.owner_id, row.ancestor.location_id, row.ancestor.flag_id)));
        }
    }
    Ok(None)
}
/// Map a corporate custody container to the station where its roles apply.
pub async fn custody_station(ex: &(impl Executor + ?Sized), location: i64, flag: i32) -> Result<Option<i64>, CallError> {
    if matches!(flag, FLAG_CORP_DELIVERIES | FLAG_CAPSULEER_DELIVERIES) { Ok(Some(location)) }
    else { infinity_storage::dao::offices::station(ex, location).await.map_err(db_err) }
}


pub async fn custody_allowed(ex: &(impl Executor + ?Sized), sde: &Sde, id: i64, me: i64, station: Option<i64>, take: bool) -> Result<Option<bool>, CallError> {
    let Some((corp, location, flag)) = corporate_custody(ex, Some(sde), id).await? else { return Ok(None) };
    let Some(target_station) = custody_station(ex, location, flag).await? else { return Ok(Some(false)) };
    let role = if take { may_take_corp_hangar(ex, me, corp, target_station, flag).await? } else { may_view_corp_hangar(ex, me, corp, target_station, flag).await? };
    if matches!(flag, FLAG_CORP_DELIVERIES | FLAG_CAPSULEER_DELIVERIES) {
        return Ok(Some(role && station == Some(location)));
    }
    // An office division also requires a currently active lease.
    let now = infinity_core::time::filetime_now();
    match infinity_storage::dao::offices::get(ex, location).await.map_err(db_err)? {
        Some(lease) => Ok(Some(role && lease.is_active(now))),
        None => Ok(Some(false)),
    }
}

/// The corporation's office at `station`, only while its lease is active.
pub async fn office_at(db: &(impl Executor + ?Sized), corp: i64, station: i64) -> Result<Option<i64>, CallError> {
    infinity_storage::dao::offices::active_at(db, corp, station, infinity_core::time::filetime_now()).await.map_err(db_err)
        .map(|lease| lease.map(|lease| lease.office_id))
}

/// Whether `item` is an office, and whose; identity is state-independent.
pub async fn office_owner(db: &(impl Executor + ?Sized), item: i64) -> Result<Option<i64>, CallError> {
    infinity_storage::dao::offices::owner(db, item).await.map_err(db_err)
}

/// Current station-scoped viewers of the item's corporate custody.
/// An inactive office lease still identifies custody but grants no ordinary
/// viewers; management asset audiences are computed separately.
pub async fn corp_item_viewers(ex: &(impl Executor + ?Sized), item: &Item) -> Result<Vec<i64>, CallError> {
    let custody = if let Some(corp) = office_owner(ex, item.location_id).await? {
        Some((corp, item.location_id, item.flag_id))
    } else if matches!(item.flag_id, FLAG_CORP_DELIVERIES | FLAG_CAPSULEER_DELIVERIES)
        && crate::corporation::is_player_corp(item.owner_id) {
        Some((item.owner_id, item.location_id, item.flag_id))
    } else {
        corporate_custody(ex, None, item.location_id).await?
    };
    let Some((corp, location, flag)) = custody else { return Ok(Vec::new()) };
    let Some(station) = custody_station(ex, location, flag).await? else { return Ok(Vec::new()) };
    let Some(role) = corp_hangar_role(flag, false) else { return Ok(Vec::new()) };
    if !matches!(flag, FLAG_CORP_DELIVERIES | FLAG_CAPSULEER_DELIVERIES) {
        let active = infinity_storage::dao::offices::get(ex, location).await.map_err(db_err)?
            .is_some_and(|lease| lease.is_active(infinity_core::time::filetime_now()));
        if !active { return Ok(Vec::new()); }
    }
    let ids = infinity_storage::dao::characters::members::active_ids(ex, corp).await.map_err(db_err)?;
    let authorities = infinity_storage::dao::characters::roles::authorities(ex, &ids).await.map_err(db_err)?;
    Ok(authorities.into_iter().filter(|authority|
        crate::corporation::allows_at(authority, corp, station, role)
    ).map(|authority| authority.character).collect())
}
