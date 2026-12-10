//! Combat item, ammunition and wreck persistence in game tables.
//! Combat policy, transactions, refusals, effects and notifications remain with services.
//! Positioned creation and cargo stack insertion live in `items::creation` and `items::transfers`.
use crate::Executor;
use crate::Error;
use super::{charges::Slave, transfers};

pub async fn delete_charge(ex: &(impl Executor + ?Sized), ship: i64, flag: i32) -> Result<u64, Error> {
    ex.execute("DELETE FROM game.module_charges WHERE ship_id = $1 AND flag_id = $2", &[&ship, &flag]).await
}
pub async fn delete_empty_charge(ex: &(impl Executor + ?Sized), ship: i64, flag: i32) -> Result<u64, Error> {
    ex.execute("DELETE FROM game.module_charges WHERE ship_id = $1 AND flag_id = $2 AND quantity = 0", &[&ship, &flag]).await
}
#[allow(clippy::too_many_arguments)]
pub async fn set_online(ex: &(impl Executor + ?Sized), item: i64, ship: i64, owner: i64, flag: i32, item_type: i32, hull_type: i32, hull_location: i64, hull_flag: i32, hull_singleton: bool, online: bool) -> Result<u64, Error> {
    ex.execute("UPDATE game.items SET online = $10 WHERE item_id = $1 AND location_id = $2 AND owner_id = $3 AND flag_id = $4 AND type_id = $5 AND singleton AND online <> $10 AND EXISTS (SELECT 1 FROM game.items hull WHERE hull.item_id = $2 AND hull.owner_id = $3 AND hull.type_id = $6 AND hull.location_id = $7 AND hull.flag_id = $8 AND hull.singleton = $9)", &[&item, &ship, &owner, &flag, &item_type, &hull_type, &hull_location, &hull_flag, &hull_singleton, &online]).await
}

pub async fn clear_banks(ex: &(impl Executor + ?Sized), ship: i64) -> Result<u64, Error> {
    ex.execute("DELETE FROM game.weapon_banks WHERE ship_id = $1", &[&ship]).await
}
pub async fn move_bank(ex: &(impl Executor + ?Sized), ship: i64, target: i64, source: i64) -> Result<(), Error> {
    ex.execute("UPDATE game.weapon_banks SET master_id = $2 WHERE ship_id = $1 AND master_id = $3", &[&ship, &target, &source]).await?;
    ex.execute("INSERT INTO game.weapon_banks (ship_id, master_id, slave_id) VALUES ($1, $2, $3)", &[&ship, &target, &source]).await?;
    Ok(())
}
pub async fn peel_first(ex: &(impl Executor + ?Sized), ship: i64, master: i64) -> Result<Option<i64>, Error> {
    Ok(ex.query_opt("DELETE FROM game.weapon_banks WHERE ship_id = $1 AND slave_id = (SELECT b.slave_id FROM game.weapon_banks b JOIN game.items i ON i.item_id = b.slave_id WHERE b.ship_id = $1 AND b.master_id = $2 ORDER BY i.flag_id, i.item_id LIMIT 1) RETURNING slave_id", &[&ship, &master]).await?.as_ref().map(Slave::from_row).map(|r| r.slave_id))
}
pub async fn destroy(ex: &(impl Executor + ?Sized), ship: i64, master: i64) -> Result<u64, Error> {
    ex.execute("DELETE FROM game.weapon_banks WHERE ship_id = $1 AND master_id = $2", &[&ship, &master]).await
}
pub async fn remove_slave(ex: &(impl Executor + ?Sized), ship: i64, slave: i64) -> Result<u64, Error> {
    ex.execute("DELETE FROM game.weapon_banks WHERE ship_id = $1 AND slave_id = $2", &[&ship, &slave]).await
}
pub async fn delete_reserved(ex: &(impl Executor + ?Sized), ship: i64, rows: &std::collections::BTreeMap<i32, (i32, i64, i64, Option<i64>)>) -> Result<bool, Error> {
    for (&flag, &(kind, quantity, _, binding_owner)) in rows {
        if ex.execute("DELETE FROM game.module_charges WHERE ship_id = $1 AND flag_id = $2 AND type_id = $3 AND quantity = $4 AND binding_owner IS NOT DISTINCT FROM $5::bigint", &[&ship, &flag, &kind, &quantity, &binding_owner]).await? == 0 { return Ok(false); }
    }
    Ok(true)
}
pub async fn insert_cargo(ex: &(impl Executor + ?Sized), ship: i64, flag: i32, rows: &std::collections::BTreeMap<(i64, i32, Option<i64>), i64>) -> Result<Vec<i64>, Error> {
    let mut ids = Vec::with_capacity(rows.len());
    for (&(owner, kind, binding_owner), &quantity) in rows {
        let id = transfers::insert(ex, kind, owner, ship, flag, quantity).await?;
        if let Some(bound) = binding_owner { super::soul_bound::bind(ex, id, bound).await?; }
        ids.push(id);
    }
    Ok(ids)
}
pub async fn apply_loads(ex: &(impl Executor + ?Sized), ship: i64, loads: &[(i64, i32, i32, i64, i64, Option<i64>)]) -> Result<bool, Error> {
    for &(_, flag, kind, quantity, _, binding_owner) in loads {
        let changed = ex.execute("INSERT INTO game.module_charges (ship_id, flag_id, type_id, quantity, binding_owner) VALUES ($1, $2, $3, $4, $5)
                         ON CONFLICT (ship_id, flag_id) DO UPDATE SET type_id = EXCLUDED.type_id, quantity = EXCLUDED.quantity, binding_owner = EXCLUDED.binding_owner
                         WHERE game.module_charges.quantity = 0 OR (game.module_charges.type_id = EXCLUDED.type_id AND game.module_charges.binding_owner IS NOT DISTINCT FROM EXCLUDED.binding_owner)", &[&ship, &flag, &kind, &quantity, &binding_owner]).await?;
        if changed != 1 { return Ok(false); }
    }
    Ok(true)
}
