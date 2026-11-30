//! Guarded item quantity updates and deletes in `game.items`.
//! This DAO has no direct client mirror or wire contract; owning services supply those.
//! Planning, transactions, refusals, notifications and World are caller concerns; other item mutations are not handled here.

use std::collections::BTreeMap;
use crate::Executor;
use super::loading::Item;

#[derive(Clone, Copy)]
pub struct QuantityChange {
    pub type_id: i32,
    pub expected_quantity: i64,
    pub quantity: Option<i64>,
    pub owner_id: i64,
    pub location_id: i64,
    pub flag_id: i32,
    pub singleton: bool,
}

impl QuantityChange {
    pub fn new(item: &Item, quantity: Option<i64>) -> Self {
        Self { type_id: item.type_id, expected_quantity: item.quantity, quantity, owner_id: item.owner_id, location_id: item.location_id, flag_id: item.flag_id, singleton: item.singleton }
    }
}

pub async fn apply(db: &(impl Executor + ?Sized), changes: &BTreeMap<i64, QuantityChange>) -> Result<bool, crate::Error> {
    for (&id, change) in changes {
        let affected = match change.quantity {
            Some(quantity) => db.execute(
                "UPDATE game.items SET quantity = $7 WHERE item_id = $1 AND quantity = $2 AND owner_id = $3 AND location_id = $4 AND flag_id = $5 AND singleton = $6 AND type_id = $8 AND jump_clone_id IS NULL",
                &[&id, &change.expected_quantity, &change.owner_id, &change.location_id, &change.flag_id, &change.singleton, &quantity, &change.type_id],
            ).await,
            None => db.execute(
                "DELETE FROM game.items WHERE item_id = $1 AND quantity = $2 AND owner_id = $3 AND location_id = $4 AND flag_id = $5 AND singleton = $6 AND type_id = $7 AND jump_clone_id IS NULL",
                &[&id, &change.expected_quantity, &change.owner_id, &change.location_id, &change.flag_id, &change.singleton, &change.type_id],
            ).await,
        }?;
        if affected == 0 { return Ok(false); }
    }
    Ok(true)
}

/// Checkpoint an actor's monotone debits under the caller's hull/checkpoint
/// gate. Repeating an already committed absolute is harmless; another item's
/// identity or a quantity below the target never matches. No row is created.
/// One ordered UNNEST batch locks and validates every existing identity before
/// any update or deletion; a rejected batch changes nothing.
pub async fn save_debits(db: &(impl Executor + ?Sized), changes: &BTreeMap<i64, QuantityChange>) -> Result<bool, crate::Error> {
    if changes.is_empty() { return Ok(true); }
    let ids: Vec<_> = changes.keys().copied().collect();
    let expected: Vec<_> = changes.values().map(|change| change.expected_quantity).collect();
    let owners: Vec<_> = changes.values().map(|change| change.owner_id).collect();
    let locations: Vec<_> = changes.values().map(|change| change.location_id).collect();
    let flags: Vec<_> = changes.values().map(|change| change.flag_id).collect();
    let singletons: Vec<_> = changes.values().map(|change| change.singleton).collect();
    let quantities: Vec<_> = changes.values().map(|change| change.quantity).collect();
    let types: Vec<_> = changes.values().map(|change| change.type_id).collect();
    let row = db.query_one(
        "WITH input AS (SELECT * FROM unnest($1::bigint[], $2::bigint[], $3::bigint[], $4::bigint[], $5::integer[], $6::boolean[], $7::bigint[], $8::integer[]) \
             AS r(item_id, expected, owner_id, location_id, flag_id, singleton, quantity, type_id)), \
         locked AS MATERIALIZED (SELECT i.item_id, i.quantity, i.owner_id, i.location_id, i.flag_id, i.singleton, i.type_id, i.jump_clone_id \
             FROM game.items i JOIN input r ON i.item_id = r.item_id ORDER BY i.item_id FOR UPDATE OF i), \
         target AS (SELECT r.item_id, r.quantity FROM input r JOIN locked i ON i.item_id = r.item_id \
             WHERE i.owner_id = r.owner_id AND i.location_id = r.location_id AND i.flag_id = r.flag_id \
             AND i.singleton = r.singleton AND i.type_id = r.type_id AND i.jump_clone_id IS NULL \
             AND i.quantity <= r.expected AND (r.quantity IS NULL OR i.quantity >= r.quantity)), \
         absent AS (SELECT r.item_id FROM input r WHERE r.quantity IS NULL AND NOT EXISTS (SELECT 1 FROM locked i WHERE i.item_id = r.item_id)), \
         admitted AS (SELECT (SELECT count(*) FROM target) + (SELECT count(*) FROM absent) = (SELECT count(*) FROM input) AS ok), \
         updated AS (UPDATE game.items i SET quantity = t.quantity FROM target t WHERE i.item_id = t.item_id \
             AND t.quantity IS NOT NULL AND (SELECT ok FROM admitted) RETURNING i.item_id), \
         deleted AS (DELETE FROM game.items i USING target t WHERE i.item_id = t.item_id \
             AND t.quantity IS NULL AND (SELECT ok FROM admitted) RETURNING i.item_id) \
         SELECT (SELECT count(*) FROM updated) + (SELECT count(*) FROM deleted) + (SELECT count(*) FROM absent) = (SELECT count(*) FROM input) AS matched",
        &[&ids, &expected, &owners, &locations, &flags, &singletons, &quantities, &types],
    ).await?;
    Ok(row.get("matched"))
}

