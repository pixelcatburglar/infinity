//! Inventory slots and item mutations using `game.items`.
//! This DAO has no direct client mirror or wire contract; owning services supply those.
//! Transactions, refusals, notifications and World are caller concerns.
//! Split stacks retain source custom information, name and exact soul-binding owner.
use crate::Executor;
use crate::Error;
use super::loading::Item;
use tokio_postgres::Row;

macro_rules! descendants_sql {
    ($suffix:literal) => {
        concat!("WITH RECURSIVE tree(id) AS (
            SELECT item_id FROM game.items WHERE item_id = ANY($1) AND jump_clone_id IS NULL
            UNION
            SELECT i.item_id FROM game.items i JOIN tree t ON i.location_id = t.id
            WHERE i.jump_clone_id IS NULL
        ) ", $suffix)
    };
}

pub struct ItemId { pub item_id: i64 }
impl ItemId { pub(super) fn from_row(r: &Row) -> Self { Self { item_id: r.get("item_id") } } }
pub struct Matched { pub matched: bool }
impl Matched { pub fn from_row(r: &Row) -> Self { Self { matched: r.get("matched") } } }
struct TypeId { type_id: i32 }
impl TypeId { fn from_row(r: &Row) -> Self { Self { type_id: r.get("type_id") } } }

/// Look up an item's type for ship and fit services.
pub async fn type_id(ex: &(impl Executor + ?Sized), item: i64) -> Result<Option<i32>, Error> {
    Ok(ex.query_opt("SELECT type_id FROM game.items WHERE item_id = $1 AND jump_clone_id IS NULL", &[&item]).await?.as_ref().map(|r| TypeId::from_row(r).type_id))
}

pub async fn split(ex: &(impl Executor + ?Sized), item: &Item, quantity: i64, owner: i64, location: i64, flag: i32, singleton: bool) -> Result<Option<i64>, Error> {
    if owner != item.owner_id && !super::soul_bound::transfer_allowed(ex, &[item.item_id], owner).await? { return Ok(None); }
    let affected = ex.execute("UPDATE game.items SET quantity = quantity - $2 WHERE item_id = $1 AND quantity = $3 AND owner_id = $4 AND location_id = $5 AND flag_id = $6 AND singleton = $7 AND type_id = $8 AND NOT singleton AND quantity > $2 AND $2 > 0 AND jump_clone_id IS NULL", &[&item.item_id, &quantity, &item.quantity, &item.owner_id, &item.location_id, &item.flag_id, &item.singleton, &item.type_id]).await?;
    if affected == 0 { return Ok(None); }
    let row = ex.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton, custom_info, name) SELECT $1, $2, $3, $4, $5, $6, custom_info, name FROM game.items WHERE item_id = $7 RETURNING item_id", &[&item.type_id, &owner, &location, &flag, &quantity, &singleton, &item.item_id]).await?;
    let new = ItemId::from_row(&row).item_id;
    super::soul_bound::copy_binding(ex, item.item_id, new).await?;
    Ok(Some(new))
}
pub async fn delete(ex: &(impl Executor + ?Sized), id: i64) -> Result<(), Error> { ex.execute("DELETE FROM game.items WHERE item_id = $1 AND jump_clone_id IS NULL", &[&id]).await?; Ok(()) }

pub async fn rename(ex: &(impl Executor + ?Sized), id: i64, name: &str, owner: i64, type_id: i32, location: i64, flag: i32, max_len: i32) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.items SET name = $2 WHERE item_id = $1 AND owner_id = $3 AND type_id = $4 AND location_id = $5 AND flag_id = $6 AND jump_clone_id IS NULL AND char_length($2) <= $7", &[&id, &name, &owner, &type_id, &location, &flag, &max_len]).await? == 1)
}

pub async fn delete_guarded(ex: &(impl Executor + ?Sized), ids: &[i64], locks: &super::parent_locks::LockedItems<'_>) -> Result<u64, Error> {
    let mut sorted = ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.iter().any(|id| !locks.is_write_locked(*id)) { return Ok(0); }
    ex.execute("DELETE FROM game.items WHERE item_id = ANY($1) AND jump_clone_id IS NULL", &[&sorted]).await
}

/// Resolve the complete descendant closure without taking locks.
pub async fn descendants(ex: &(impl Executor + ?Sized), roots: &[i64]) -> Result<Vec<i64>, Error> {
    Ok(ex.query(
        descendants_sql!("SELECT id FROM tree ORDER BY id"),
        &[&roots],
    ).await?.iter().map(|row| row.get("id")).collect())
}

/// Whether a clone-marked row is immediately below any verified subtree parent.
pub async fn has_clone_child(ex: &(impl Executor + ?Sized), parents: &[i64]) -> Result<bool, Error> {
    Ok(ex.query_opt("SELECT 1 FROM game.items WHERE location_id = ANY($1) AND jump_clone_id IS NOT NULL LIMIT 1", &[&parents]).await?.is_some())
}

/// Read the subtree and supplied ancestors before classifying lock requests.
pub async fn descendants_and_ancestors(ex: &(impl Executor + ?Sized), roots: &[i64], ancestors: &[i64]) -> Result<Vec<i64>, Error> {
    let mut ids = descendants(ex, roots).await?;
    ids.extend_from_slice(ancestors);
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub async fn move_item(ex: &(impl Executor + ?Sized), item: &Item, location: i64, flag: i32, owner: i64, singleton: bool) -> Result<bool, Error> {
    if owner != item.owner_id && !super::soul_bound::transfer_allowed(ex, &[item.item_id], owner).await? { return Ok(false); }
    let row = ex.query_one("WITH changed AS (
                   UPDATE game.items SET location_id = $2, flag_id = $3, owner_id = $4, singleton = $5,
                   x = NULL, y = NULL, z = NULL,
                   ship_assembly_id = CASE WHEN $5 THEN ship_assembly_id ELSE NULL END
                   WHERE item_id = $1 AND owner_id = $6 AND location_id = $7 AND flag_id = $8 AND quantity = $9 AND singleton = $10 AND type_id = $11 AND jump_clone_id IS NULL
                   RETURNING item_id, owner_id, singleton
               ), removed AS (
                   DELETE FROM game.ship_skin_applications a USING changed c
                   WHERE a.ship_item_id = c.item_id AND (a.character_id <> c.owner_id OR NOT c.singleton)
               ) SELECT EXISTS (SELECT 1 FROM changed) AS matched",
        &[&item.item_id, &location, &flag, &owner, &singleton, &item.owner_id, &item.location_id, &item.flag_id, &item.quantity, &item.singleton, &item.type_id]).await?;
    Ok(Matched::from_row(&row).matched)
}

struct PilotedShip { ship_id: i64 }
impl PilotedShip {
    fn from_row(row: &Row) -> Self { Self { ship_id: row.get("ship_id") } }
}

/// Live characters currently piloting any of `ships` (game.characters.ship_id);
/// destruction callers refuse when a subtree hull is in active use.
pub async fn actively_piloted(ex: &(impl Executor + ?Sized), ships: &[i64]) -> Result<Vec<i64>, Error> {
    Ok(ex.query("SELECT DISTINCT ship_id FROM game.characters WHERE ship_id = ANY($1) AND ship_id IS NOT NULL AND NOT deleted", &[&ships]).await?
        .iter().map(|row| PilotedShip::from_row(row).ship_id).collect())
}
