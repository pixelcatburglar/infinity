//! Transactional claim of an inventory-backed wreck in game.items.
//! The owning effect supplies the SDE type, transaction and post-commit effects.
//! Loot and rights metadata move to the replacement root before this claim's
//! final delete runs; the delete never touches children.
use crate::Executor;
use crate::Error;

/// Lock the exact positioned root for this transaction only; `false` means
/// it is already gone and nothing may be salvaged from it.
pub async fn claim(ex: &(impl Executor + ?Sized), id: i64, system: i64, type_id: i32) -> Result<bool, Error> {
    Ok(ex.query_opt("SELECT item_id FROM game.items WHERE item_id = $1 AND location_id = $2 AND type_id = $3 AND singleton AND x IS NOT NULL AND y IS NOT NULL AND z IS NOT NULL FOR UPDATE", &[&id, &system, &type_id]).await?.is_some())
}

/// Delete the already-claimed positioned root after its replacement and
/// rights exist in the same transaction.
pub async fn delete_claimed(ex: &(impl Executor + ?Sized), id: i64, system: i64, type_id: i32) -> Result<bool, Error> {
    Ok(ex.execute("DELETE FROM game.items WHERE item_id = $1 AND location_id = $2 AND type_id = $3 AND singleton AND x IS NOT NULL AND y IS NOT NULL AND z IS NOT NULL", &[&id, &system, &type_id]).await? == 1)
}
