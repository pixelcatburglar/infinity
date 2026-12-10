//! Sparse instance binding persistence for the client's soulBound service.
//! Uses game.item_soul_bindings and game.items; transactions, custody and notifications
//! remain caller-owned. Permanent type restrictions are independent of these rows.
use std::collections::HashMap;
use crate::{Error, Executor};

struct Binding { item_id: i64, owner_id: i64 }
impl Binding {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { item_id: row.get("item_id"), owner_id: row.get("bound_owner_id") }
    }
}

pub async fn bindings(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<HashMap<i64, i64>, Error> {
    Ok(ex.query("SELECT item_id, bound_owner_id FROM game.item_soul_bindings WHERE item_id = ANY($1)", &[&ids]).await?
        .iter().map(|row| { let b = Binding::from_row(row); (b.item_id, b.owner_id) }).collect())
}

pub async fn bind(ex: &(impl Executor + ?Sized), item: i64, owner: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.item_soul_bindings (item_id, bound_owner_id) VALUES ($1, $2) ON CONFLICT (item_id) DO UPDATE SET bound_owner_id = EXCLUDED.bound_owner_id", &[&item, &owner]).await?;
    Ok(())
}

pub async fn unbind_if_bound(ex: &(impl Executor + ?Sized), item: i64, owner: i64) -> Result<bool, Error> {
    Ok(ex.execute("DELETE FROM game.item_soul_bindings WHERE item_id = $1 AND bound_owner_id = $2", &[&item, &owner]).await? == 1)
}

/// New physical rows inherit the exact source identity, never a type-list inference.
pub async fn copy_binding(ex: &(impl Executor + ?Sized), source: i64, new: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.item_soul_bindings (item_id, bound_owner_id) SELECT $2, bound_owner_id FROM game.item_soul_bindings WHERE item_id = $1", &[&source, &new]).await?;
    Ok(())
}

/// Includes roots and every inventory descendant; UNION terminates ancestry cycles.
pub async fn descendant_bindings(ex: &(impl Executor + ?Sized), roots: &[i64]) -> Result<HashMap<i64, i64>, Error> {
    Ok(ex.query("WITH RECURSIVE tree(item_id) AS (SELECT item_id FROM game.items WHERE item_id = ANY($1) UNION SELECT i.item_id FROM game.items i JOIN tree t ON i.location_id = t.item_id) SELECT b.item_id, b.bound_owner_id FROM game.item_soul_bindings b JOIN tree t USING (item_id)", &[&roots]).await?
        .iter().map(|row| { let b = Binding::from_row(row); (b.item_id, b.owner_id) }).collect())
}

/// Ownership changes must include the whole physical tree, not just its root.
pub async fn transfer_allowed(ex: &(impl Executor + ?Sized), roots: &[i64], owner: i64) -> Result<bool, Error> {
    let row = ex.query_one(
        "WITH RECURSIVE tree(item_id) AS (
             SELECT item_id FROM game.items WHERE item_id = ANY($1)
             UNION SELECT i.item_id FROM game.items i JOIN tree t ON i.location_id = t.item_id
         ), owners AS (
             SELECT b.bound_owner_id AS owner FROM game.item_soul_bindings b JOIN tree t USING (item_id)
             UNION ALL SELECT c.binding_owner FROM game.module_charges c JOIN tree t ON t.item_id = c.ship_id WHERE c.binding_owner IS NOT NULL
             UNION ALL SELECT p.binding_owner FROM game.pending_reloads p JOIN tree t ON t.item_id = p.ship_id OR t.item_id = p.source_location_id WHERE p.binding_owner IS NOT NULL
         ) SELECT NOT EXISTS (SELECT 1 FROM owners WHERE owner <> $2) AS allowed",
        &[&roots, &owner],
    ).await?;
    Ok(row.get("allowed"))
}
