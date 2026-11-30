//! Clone lifecycle for clonejumpsvc.py, backed by game.jump_clones and real
//! dormant game.items. Station and ship clones share one deletion path.
//! Callers hold the market guard and transaction through post-commit dispatch.

use std::sync::Arc;
use marshal::Value;
use infinity_core::messages;
use {infinity_storage::{dao::{characters::clones as clone_dao, items::clones as item_dao}, Executor}, crate::{db::outbox::Outbox}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::identity::Identity; use infinity_economy::wallets;
use infinity_sde::Sde;
use super::{policy, CloneEffect, MAX_CLONE_NAME_LENGTH};

fn missing() -> CallError { notify_error(messages::JUMP_CLONE_NOT_FOUND) }

pub(super) fn invalidate<E>(outbox: &mut Outbox<E>, owner: i64, clone: &clone_dao::CloneRow) {
    outbox.notify_pilot(owner, "OnJumpCloneCacheInvalidated", vec![]);
    match clone.kind {
        clone_dao::CloneLocation::Station => outbox.notify_pilot(owner, "OnStationJumpCloneCacheInvalidated", vec![Value::Int(clone.location_id), Value::Int(owner)]),
        clone_dao::CloneLocation::Ship => outbox.notify_pilot(owner, "OnShipJumpCloneCacheInvalidated", crate::space::clone_bays::cache_args(clone.location_id, owner)),
    }
}

/// Caller owns the transaction and has locked the authoritative character.
pub(super) async fn create_empty_clone_tx(ex: &(impl Executor + ?Sized), owner: i64, location: i64) -> Result<clone_dao::CloneRow, CallError> {
    clone_dao::create(ex, owner, location).await.map_err(db_err)
}

/// Caller has authorized the owner and locked the character, clone and items.
/// Deletes actual dormant implants and their cascading attributes, never the active brain.
pub(super) async fn destroy_clone_and_implants_tx<E>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, owner: i64, clone: &clone_dao::CloneRow) -> Result<(), CallError> {
    if clone.owner_id != owner { return Err(missing()); }
    let implants = item_dao::list(ex, owner, clone.clone_id).await.map_err(db_err)?;
    if item_dao::destroy(ex, owner, clone.clone_id).await.map_err(db_err)? != implants.len() as u64 { return Err(missing()); }
    if clone_dao::destroy(ex, clone.clone_id, owner).await.map_err(db_err)? != 1 { return Err(missing()); }
    invalidate(outbox, owner, clone);
    Ok(())
}

/// Caller holds the market guard and transaction; policy locks the owner and clones.
pub(super) async fn install_tx(ex: &(impl infinity_social::skills::runtime::SkillExecutor + ?Sized), outbox: &mut Outbox<CloneEffect>, sde: &Arc<Sde>, id: &Identity, now: i64) -> Result<(), CallError> {
    policy::ensure_install_tx(ex, sde, id, now).await?;
    let station = id.station_id.ok_or_else(missing)?;
    let created = create_empty_clone_tx(ex, id.char_id, station).await?;
    wallets::debit(ex, outbox, id.char_id, infinity_core::isk::IskAmount::from_isk(policy::service_fee())?).await?;
    invalidate(outbox, id.char_id, &created);
    Ok(())
}

/// Caller holds the market guard and transaction.
pub(super) async fn destroy_tx(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<CloneEffect>, sde: &Arc<Sde>, id: &Identity, clone_id: i64) -> Result<(), CallError> {
    let owned = clone_dao::clones(ex, id.char_id).await.map_err(db_err)?;
    if owned.iter().any(|clone| clone.clone_id == clone_id) {
        clone_dao::lock_character(ex, id.char_id).await.map_err(db_err)?.ok_or_else(missing)?;
        let owned = clone_dao::lock_clones(ex, id.char_id).await.map_err(db_err)?;
        let clone = owned.iter().find(|clone| clone.clone_id == clone_id).ok_or_else(missing)?;
        item_dao::lock(ex, id.char_id).await.map_err(db_err)?;
        return destroy_clone_and_implants_tx(ex, outbox, id.char_id, clone).await;
    }
    let ship = id.ship_id.ok_or_else(missing)?;
    let carried = clone_dao::carrier_clones(ex, &[ship]).await.map_err(db_err)?;
    let captured_owner = carried.iter().find(|clone| clone.clone_id == clone_id && clone.location_id == ship).ok_or_else(missing)?.owner_id;
    let mut characters = [id.char_id, captured_owner];
    characters.sort_unstable();
    for character in characters { clone_dao::lock_character(ex, character).await.map_err(db_err)?.ok_or_else(missing)?; }
    let character = clone_dao::lock_character(ex, id.char_id).await.map_err(db_err)?.ok_or_else(missing)?;
    if character.ship_id != Some(ship) { return Err(missing()); }
    let owned = clone_dao::lock_clones(ex, captured_owner).await.map_err(db_err)?;
    let clone = owned.iter().find(|row| row.clone_id == clone_id && row.location_id == ship && row.owner_id == captured_owner).ok_or_else(missing)?;
    let requests = [infinity_storage::dao::items::parent_locks::LockRequest { item_id: ship, strength: infinity_storage::dao::items::parent_locks::LockStrength::Share }];
    let locked = infinity_service::items::custody::lock_items(ex, sde, &requests, &[]).await?;
    let hull = locked.row(ship).ok_or_else(missing)?;
    item_dao::lock(ex, clone.owner_id).await.map_err(db_err)?;
    let types: Vec<_> = item_dao::list(ex, clone.owner_id, clone.clone_id).await.map_err(db_err)?.iter().map(|item| item.type_id).collect();
    destroy_clone_and_implants_tx(ex, outbox, clone.owner_id, clone).await?;
    crate::services::clones::carrier::notice_for(ex, outbox, clone, &types, hull.owner_id, crate::services::clones::carrier::CarrierCloneLoss::CaptainEvicted { destroyer: id.char_id }, 0).await
}

/// Caller holds the market guard and transaction.
pub(super) async fn rename_tx(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<CloneEffect>, id: &Identity, clone_id: i64, name: &str) -> Result<(), CallError> {
    if name.chars().count() > MAX_CLONE_NAME_LENGTH || name.contains('\0') { return Err(notify_error(messages::clones::INVALID_CLONE_NAME)); }
    clone_dao::lock_character(ex, id.char_id).await.map_err(db_err)?.ok_or_else(missing)?;
    let clones = clone_dao::lock_clones(ex, id.char_id).await.map_err(db_err)?;
    let clone = clones.iter().find(|clone| clone.clone_id == clone_id).ok_or_else(missing)?;
    if clone_dao::rename(ex, clone_id, id.char_id, name).await.map_err(db_err)? != 1 { return Err(missing()); }
    invalidate(outbox, id.char_id, clone);
    Ok(())
}

/// Caller has checked the real GM or QA role and holds the transaction.
pub(super) async fn reset_tx(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<CloneEffect>, id: &Identity) -> Result<(), CallError> {
    let character = clone_dao::lock_character(ex, id.char_id).await.map_err(db_err)?.ok_or_else(missing)?;
    if clone_dao::reset_last_jump(ex, id.char_id).await.map_err(db_err)? != 1 { return Err(missing()); }
    outbox.notify_pilot(id.char_id, "OnJumpCloneCacheInvalidated", vec![]);
    if let Some(location) = character.station_id {
        outbox.notify_pilot(id.char_id, "OnStationJumpCloneCacheInvalidated", vec![Value::Int(location), Value::Int(id.char_id)]);
    }
    Ok(())
}

#[cfg(all(test, feature = "tests-ships"))] mod tests;
