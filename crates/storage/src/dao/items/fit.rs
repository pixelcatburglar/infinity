//! Active fit data from game items and module charges; skill levels come from `skills::levels`.
//! This DAO has no direct client service; dogma evaluation and SDE category filtering remain in the caller.
//! Brain reads use an explicit FILETIME and exclude expired boosters, including before cleanup.
//! Shared item type lookup lives in `items::inventory`; activation and consumption are not handled here.
//! `flagHiddenModifers` rows ship alongside ordinary fit flags as candidates;
//! the loader decides whether they are the hull's recognized stance mode.
use crate::Executor;
use crate::Error;
use infinity_core::consts::{FLAG_BOOSTER, FLAG_FITTING_FIRST, FLAG_FITTING_LAST, FLAG_HIDDEN_MODIFIERS, FLAG_IMPLANT, FLAG_RIG_FIRST, FLAG_RIG_LAST, FLAG_SUBSYSTEM_FIRST, FLAG_SUBSYSTEM_LAST};
use super::brain::BrainItem;
use tokio_postgres::Row;

pub mod snapshot;

/// Persist accepted online transitions under the already locked hull and modules.
pub async fn online_many(ex: &(impl Executor + ?Sized), hull: &super::loading::Item, modules: &[&super::loading::Item]) -> Result<u64, Error> {
    if modules.is_empty() { return Ok(0); }
    let ids: Vec<i64> = modules.iter().map(|m| m.item_id).collect();
    let flags: Vec<i32> = modules.iter().map(|m| m.flag_id).collect();
    let types: Vec<i32> = modules.iter().map(|m| m.type_id).collect();
    ex.execute("UPDATE game.items m SET online=true FROM UNNEST($1::bigint[], $2::integer[], $3::integer[]) u(item_id,flag_id,type_id)
        WHERE m.item_id=u.item_id AND m.flag_id=u.flag_id AND m.type_id=u.type_id AND m.location_id=$4 AND m.owner_id=$5 AND m.singleton AND NOT m.online
        AND EXISTS (SELECT 1 FROM game.items h WHERE h.item_id=$4 AND h.owner_id=$5 AND h.type_id=$6 AND h.location_id=$7 AND h.flag_id=$8 AND h.singleton=$9)",
        &[&ids, &flags, &types, &hull.item_id, &hull.owner_id, &hull.type_id, &hull.location_id, &hull.flag_id, &hull.singleton]).await
}

pub struct Module { pub item_id: i64, pub type_id: i32, pub online: bool, pub flag_id: i32 }
impl Module { fn from_row(r: &Row) -> Self { Self { item_id: r.get("item_id"), type_id: r.get("type_id"), online: r.get("online"), flag_id: r.get("flag_id") } } }

pub struct Drone { pub item_id: i64, pub type_id: i32 }
impl Drone { fn from_row(r: &Row) -> Self { Self { item_id: r.get("item_id"), type_id: r.get("type_id") } } }

pub async fn brain_items(ex: &(impl Executor + ?Sized), char_id: i64, at: i64) -> Result<Vec<BrainItem>, Error> {
    Ok(ex.query("SELECT item_id, type_id, flag_id, brain_slot, brain_activated_at, brain_expires_at, brain_effect_ids FROM game.items WHERE owner_id = $1 AND location_id = $1 AND flag_id IN ($2, $3) AND jump_clone_id IS NULL AND (flag_id <> $2 OR ((brain_activated_at IS NULL OR brain_activated_at <= $4) AND (brain_expires_at IS NULL OR brain_expires_at > $4))) ORDER BY item_id",
        &[&char_id, &FLAG_BOOSTER, &FLAG_IMPLANT, &at]).await?.iter().map(BrainItem::from_row).collect())
}

pub async fn modules(ex: &(impl Executor + ?Sized), ship: i64) -> Result<Vec<Module>, Error> {
    Ok(ex.query("SELECT item_id, type_id, COALESCE(online, false) AS online, flag_id FROM game.items WHERE location_id = $1
                 AND (flag_id BETWEEN $2 AND $3 OR flag_id BETWEEN $4 AND $5 OR flag_id BETWEEN $6 AND $7 OR flag_id = $8)",
        &[&ship, &FLAG_FITTING_FIRST, &FLAG_FITTING_LAST, &FLAG_RIG_FIRST, &FLAG_RIG_LAST, &FLAG_SUBSYSTEM_FIRST, &FLAG_SUBSYSTEM_LAST, &FLAG_HIDDEN_MODIFIERS]).await?.iter().map(Module::from_row).collect())
}

/// Owned hulls containing online fitting items, in hull lock order.
pub async fn owner_online_ships(ex: &(impl Executor + ?Sized), owner: i64) -> Result<Vec<i64>, Error> {
    Ok(ex.query("SELECT DISTINCT h.item_id AS ship_id FROM game.items h JOIN game.items m ON m.location_id = h.item_id AND m.owner_id = h.owner_id
                 WHERE h.owner_id = $1 AND m.online AND (m.flag_id BETWEEN $2 AND $3 OR m.flag_id BETWEEN $4 AND $5 OR m.flag_id BETWEEN $6 AND $7)
                 ORDER BY h.item_id",
        &[&owner, &FLAG_FITTING_FIRST, &FLAG_FITTING_LAST, &FLAG_RIG_FIRST, &FLAG_RIG_LAST, &FLAG_SUBSYSTEM_FIRST, &FLAG_SUBSYSTEM_LAST]).await?.iter().map(|row| row.get("ship_id")).collect())
}
