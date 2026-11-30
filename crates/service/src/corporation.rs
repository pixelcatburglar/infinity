//! Current corporation authority and scoped role evaluation.
//! Mirrors corporation `corp_util.CanEditRole` and `CanEditBase` against game member and title rows.
//! Permissions are read from the database at each protected operation, not from a client session.
use infinity_core::consts::{ROLE_ACCOUNTANT, ROLE_DIRECTOR, ROLE_JUNIOR_ACCOUNTANT};
use {infinity_storage::{dao::characters::roles, Executor}, crate::call::{db_err, CallError}};

pub type Authority = roles::Authority;

pub async fn load(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<Authority>, CallError> {
    roles::authority(ex, character).await.map_err(db_err)
}
pub fn active_ceo(authority: &Authority, character: i64) -> bool {
    authority.live && authority.ceo == Some(character) && authority.roles[0] & ROLE_DIRECTOR != 0
}
pub async fn is_active_ceo(ex: &(impl Executor + ?Sized), character: i64, corporation: i64) -> Result<bool, CallError> {
    Ok(load(ex, character).await?.is_some_and(|authority| authority.corporation == corporation && active_ceo(&authority, character)))
}
pub fn at_station(authority: &Authority, station: i64) -> i64 {
    let scope = if authority.headquarters == Some(station) { 1 } else if authority.base == Some(station) { 2 } else { 3 };
    authority.roles[0] | authority.roles[scope]
}
pub fn allows_at(authority: &Authority, corporation: i64, station: i64, role: i64) -> bool {
    authority.live && authority.corporation == corporation && (authority.roles[0] & ROLE_DIRECTOR != 0 || at_station(authority, station) & role != 0)
}
pub fn allows(authority: &Authority, corporation: i64, role: i64) -> bool {
    authority.live && authority.corporation == corporation && (authority.roles[0] & ROLE_DIRECTOR != 0 || authority.roles[0] & role != 0)
}
pub async fn has(ex: &(impl Executor + ?Sized), character: i64, corporation: i64, role: i64) -> Result<bool, CallError> {
    Ok(load(ex, character).await?.is_some_and(|a| allows(&a, corporation, role)))
}
pub async fn has_at(ex: &(impl Executor + ?Sized), character: i64, corporation: i64, station: i64, role: i64) -> Result<bool, CallError> {
    Ok(load(ex, character).await?.is_some_and(|a| allows_at(&a, corporation, station, role)))
}

/// The corporation asset-manager authority shared by the corporation assets
/// broker and private owner-asset reports: accountant, junior accountant or
/// director roles on a live same-corporation authority, or the active CEO.
pub fn asset_manager(authority: &Authority, corporation: i64, character: i64) -> bool {
    authority.character == character && authority.corporation == corporation
        && (allows(authority, corporation, ROLE_ACCOUNTANT | ROLE_JUNIOR_ACCOUNTANT | ROLE_DIRECTOR)
            || active_ceo(authority, character))
}

/// Client `corp_util.CanEditRole`; scope is global, HQ, base or other.
pub fn can_edit_role(role: i64, grantable: bool, target_ceo: bool, target_director: bool, actor_ceo: bool,
                 actor_director: bool, scope: usize, actor_base: Option<i64>, target_base: Option<i64>, grants: [i64; 4]) -> bool {
    if grantable {
        return role != ROLE_DIRECTOR && actor_director && !target_ceo && !target_director;
    }
    if target_ceo || (target_director && !actor_ceo) || (target_director && role != ROLE_DIRECTOR) {
        return false;
    }
    if scope == 2 {
        if actor_ceo || (actor_director && !target_director) { return true; }
        if actor_base != target_base { return false; }
    }
    grants.get(scope).is_some_and(|mask| mask & role == role)
}

/// Client `corp_util.CanEditBase`.
pub fn can_edit_base(actor_ceo: bool, actor_director: bool) -> bool {
    actor_ceo || actor_director
}

#[cfg(test)]
mod tests;

/// Player-owned corporation ID range from the shared identity constants.
pub fn is_player_corp(id: i64) -> bool {
    id >= infinity_core::consts::MIN_PLAYER_CORPORATION_ID && id <= infinity_core::consts::MAX_PLAYER_CORPORATION_ID
}

/// The corporation `char_id` is in, and their role mask (titles included).
pub async fn membership(db: &(impl Executor + ?Sized), char_id: i64) -> Result<(i64, i64), CallError> {
    let row = infinity_storage::dao::corporations::registry::membership(db, char_id).await.map_err(db_err)?;
    Ok((row.corporation_id, row.effective_roles))
}
