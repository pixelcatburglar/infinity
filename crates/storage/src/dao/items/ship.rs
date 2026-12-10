//! Ship item persistence in game.items, game.module_charges, game.weapon_banks,
//! game.pending_reloads, game.ship_stances, game.insurance and game.blueprints.
//! Shared item type lookup and positioned creation live in `items::inventory` and `items::creation`.
//! Reload start, completion, return and recovery lock the ship item row as their
//! first transaction statement, before acquiring child rows in their usual order.
//! Ship loss instead fences its entire contents closure through the shared item
//! lock order, hulls before other items; `delete_lost` cleans combat attachments
//! for the whole closure and deletes only non-retained physical and blueprint rows.
//! A validated frigate escape-bay survivor is relocated out of the lost hull
//! under the same retained token before deletion, so the recomputed closure
//! leaves it; guarded relocation failures roll back the whole loss.
use infinity_core::consts::FLAG_FRIGATE_ESCAPE_BAY;
use crate::Executor;
use tokio_postgres::Row;
use super::inventory;
struct Hull { type_id: i32 }
impl Hull { fn from_row(row: &Row) -> Self { Self { type_id: row.get("type_id") } } }
pub async fn lock_owned_at(ex: &(impl Executor + ?Sized), ship: i64, owner: i64, location: i64, flag: i32) -> Result<Option<i32>, crate::Error> {
    Ok(ex.query_opt("SELECT type_id FROM game.items WHERE item_id=$1 AND owner_id=$2 AND location_id=$3 AND flag_id=$4 AND singleton AND quantity=1 AND jump_clone_id IS NULL FOR UPDATE", &[&ship, &owner, &location, &flag]).await?.as_ref().map(|row| Hull::from_row(row).type_id))
}
pub async fn lock_reload_ship(ex:&(impl Executor+?Sized), ship:i64)->Result<bool,crate::Error> {
    Ok(ex.query_opt("SELECT item_id FROM game.items WHERE item_id = $1 FOR UPDATE", &[&ship]).await?.is_some())
}
pub async fn undock(ex:&(impl Executor+?Sized), ship:i64, system:i64, pos:[f64;3])->Result<u64,crate::Error> { ex.execute("UPDATE game.items SET location_id = $2, flag_id = 0, x = $3, y = $4, z = $5 WHERE item_id = $1", &[&ship,&system,&pos[0],&pos[1],&pos[2]]).await }
pub async fn position(ex:&(impl Executor+?Sized), ship:i64, system:i64, pos:[f64;3])->Result<u64,crate::Error> { ex.execute("UPDATE game.items SET location_id = $2, x = $3, y = $4, z = $5 WHERE item_id = $1", &[&ship,&system,&pos[0],&pos[1],&pos[2]]).await }
/// Relocate a validated frigate escape-bay survivor out of its lost host to
/// the first-lethal position. The caller holds UPDATE locks on the host and
/// candidate rows through `locks`; the write stays guarded by the candidate's
/// original custody rather than an unconditional undock.
pub async fn extract_escape_ship(
    ex: &(impl Executor + ?Sized), locks: &super::parent_locks::LockedItems<'_>,
    host: i64, candidate: i64, owner: i64, type_id: i32, system: i64, position: [f64; 3],
) -> Result<bool, crate::Error> {
    if !locks.is_write_locked(host) || !locks.is_write_locked(candidate) {
        return Err(crate::Error::InvalidItemLockRequest("escape extraction requires update-locked host and candidate"));
    }
    if !position.iter().all(|v| v.is_finite()) { return Ok(false); }
    Ok(ex.execute("UPDATE game.items SET location_id = $3, flag_id = 0, x = $4, y = $5, z = $6 WHERE item_id = $1 AND location_id = $2 AND flag_id = $7 AND type_id = $8 AND owner_id = $9 AND singleton AND quantity = 1 AND jump_clone_id IS NULL", &[&candidate, &host, &system, &position[0], &position[1], &position[2], &FLAG_FRIGATE_ESCAPE_BAY, &type_id, &owner]).await? == 1)
}

/// Loaded charges and exact binding identity in the remaining physical ship closure,
/// after actor writes settle; dropped stacks must preserve this identity.
pub struct LossCharge {
    pub ship: i64,
    pub flag: i32,
    pub type_id: i32,
    pub quantity: i64,
    pub binding_owner: Option<i64>,
}

pub async fn loss_charges(ex: &(impl Executor + ?Sized), ships: &[i64]) -> Result<Vec<LossCharge>, crate::Error> {
    Ok(ex.query(
        "SELECT ship_id, flag_id, type_id, quantity, binding_owner FROM game.module_charges WHERE ship_id = ANY($1) ORDER BY ship_id, flag_id, type_id",
        &[&ships],
    ).await?.iter().map(|row| LossCharge {
        ship: row.get("ship_id"), flag: row.get("flag_id"),
        type_id: row.get("type_id"), quantity: row.get("quantity"),
        binding_owner: row.get("binding_owner"),
    }).collect())
}

/// Dropped fittings no longer carry the destroyed ship's online state.
pub async fn offline_dropped(ex: &(impl Executor + ?Sized), items: &[i64]) -> Result<(), crate::Error> {
    ex.execute("UPDATE game.items SET online = false WHERE item_id = ANY($1) AND online", &[&items]).await?;
    Ok(())
}

/// Delete the current loss closure except the strictly ordered retained subset.
/// Combat attachments are cleaned for the whole closure before custody moves.
pub async fn delete_lost(ex:&(impl Executor+?Sized), ship:i64, retained:&[i64])->Result<(),crate::Error> {
    let closure = inventory::descendants(ex, &[ship]).await?;
    if retained.windows(2).any(|pair| pair[0] >= pair[1])
        || retained.iter().any(|id| !closure.contains(id)) {
        return Err(crate::Error::StaleSnapshot("invalid retained loss items"));
    }
    if closure.is_empty() { return Ok(()); }
    let reservations = super::pending_reloads::intersecting(ex, &closure).await?;
    let ids: Vec<i64> = reservations.iter().map(|row| row.reload_id).collect();
    if super::pending_reloads::lock_ids(ex, &ids).await? != reservations {
        return Err(crate::Error::StaleSnapshot("loss snapshot changed"));
    }
    for row in &reservations { super::pending_reloads::take(ex, row.reload_id).await?; }
    ex.execute("DELETE FROM game.module_charges WHERE ship_id = ANY($1)", &[&closure]).await?;
    ex.execute("DELETE FROM game.weapon_banks WHERE ship_id = ANY($1) OR master_id = ANY($1) OR slave_id = ANY($1)", &[&closure]).await?;
    // A retained repairable hull loses its mode item with the closure; drop
    // its stance timing too; the items FK only cascades for deleted hulls.
    super::ship_stance::clear(ex, &closure).await?;
    crate::dao::insurance::void_many(ex, &closure).await?;
    let destroyed: Vec<_> = closure.iter().copied().filter(|id| retained.binary_search(id).is_err()).collect();
    crate::dao::industry::delete_blueprint_state(ex, &destroyed).await?;
    // Fighter tube bindings restrict their squadron item; clear them first so
    // the destroyed subset can go. Member loss receipts stay untouched.
    super::fighters::clear_tubes(ex, &destroyed).await?;
    super::fighters::detach_controllers(ex, &closure).await?;
    ex.execute("DELETE FROM game.items WHERE item_id = ANY($1)", &[&destroyed]).await?;
    Ok(())
}

