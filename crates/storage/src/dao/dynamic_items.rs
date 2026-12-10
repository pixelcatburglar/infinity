//! Mutation provenance, disabled state and raw factors in `game.dynamic_items`
//! and `game.dynamic_item_modifiers`; effective bases use `game.item_attributes`.
//! The client consumes dynamic item dogma through
//! `eve/common/script/dogma/baseDogmaLocation.py`; this DAO has no wire contract.
//! Mutation rules, transactions and notifications belong to the caller.
use std::collections::BTreeMap;
use crate::Executor;
use tokio_postgres::Row;

#[derive(Clone)]
pub struct MutationMetadata {
    pub item_id: i64,
    pub source_item_id: i64,
    pub mutator_item_id: i64,
    pub source_type_id: i32,
    pub mutator_type_id: i32,
    pub result_type_id: i32,
    pub creator_id: i64,
    pub created_at: i64,
    pub mutation_disabled: bool,
    pub modifiers: BTreeMap<i32, f64>,
}

impl MutationMetadata {
    fn from_row(row: &Row) -> Self {
        let attribute_ids: Vec<i32> = row.get("attribute_ids");
        let factors: Vec<f64> = row.get("factors");
        Self {
            item_id: row.get("item_id"),
            source_item_id: row.get("source_item_id"),
            mutator_item_id: row.get("mutator_item_id"),
            source_type_id: row.get("source_type_id"),
            mutator_type_id: row.get("mutator_type_id"),
            result_type_id: row.get("result_type_id"),
            creator_id: row.get("creator_id"),
            created_at: row.get("created_at"),
            mutation_disabled: row.get("mutation_disabled"),
            modifiers: attribute_ids.into_iter().zip(factors).collect(),
        }
    }
}

pub async fn get(ex: &(impl Executor + ?Sized), item: i64) -> Result<Option<MutationMetadata>, crate::Error> {
    Ok(for_items(ex, &[item]).await?.pop())
}

/// Cold-load mutation inputs for a fit in one query, ordered by physical identity.
pub async fn for_items(ex: &(impl Executor + ?Sized), items: &[i64]) -> Result<Vec<MutationMetadata>, crate::Error> {
    Ok(ex.query(
        "SELECT d.item_id, d.source_item_id, d.mutator_item_id, d.source_type_id, d.mutator_type_id, d.result_type_id, d.creator_id, d.created_at, d.mutation_disabled, ARRAY(SELECT m.attribute_id FROM game.dynamic_item_modifiers m WHERE m.item_id = d.item_id ORDER BY m.attribute_id) AS attribute_ids, ARRAY(SELECT m.factor FROM game.dynamic_item_modifiers m WHERE m.item_id = d.item_id ORDER BY m.attribute_id) AS factors FROM game.dynamic_items d WHERE d.item_id = ANY($1) ORDER BY d.item_id",
        &[&items],
    ).await?.iter().map(MutationMetadata::from_row).collect())
}

pub async fn insert(ex: &(impl Executor + ?Sized), metadata: &MutationMetadata) -> Result<(), crate::Error> {
    ex.execute(
        "INSERT INTO game.dynamic_items (item_id, source_item_id, mutator_item_id, source_type_id, mutator_type_id, result_type_id, creator_id, created_at, mutation_disabled) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        &[&metadata.item_id, &metadata.source_item_id, &metadata.mutator_item_id,
          &metadata.source_type_id, &metadata.mutator_type_id, &metadata.result_type_id,
          &metadata.creator_id, &metadata.created_at, &metadata.mutation_disabled],
    ).await?;
    let (attribute_ids, factors): (Vec<i32>, Vec<f64>) = metadata.modifiers.iter().map(|(&id, &factor)| (id, factor)).unzip();
    ex.execute(
        "INSERT INTO game.dynamic_item_modifiers (item_id, attribute_id, factor) SELECT $1, attribute_id, factor FROM unnest($2::integer[], $3::double precision[]) AS modifiers(attribute_id, factor) ORDER BY attribute_id",
        &[&metadata.item_id, &attribute_ids, &factors],
    ).await?;
    Ok(())
}

/// Change only the observed mutation state; callers own the surrounding transaction.
pub async fn set_disabled_if(ex: &(impl Executor + ?Sized), item: i64, expected: bool, disabled: bool) -> Result<bool, crate::Error> {
    Ok(ex.execute(
        "UPDATE game.dynamic_items SET mutation_disabled = $3 WHERE item_id = $1 AND mutation_disabled = $2 AND mutation_disabled <> $3",
        &[&item, &expected, &disabled],
    ).await? != 0)
}

/// Disable retained dynamic items in lock order and return only newly disabled IDs.
pub async fn disable_many(ex: &(impl Executor + ?Sized), items: &[i64]) -> Result<Vec<i64>, crate::Error> {
    Ok(ex.query(
        "WITH targets AS (SELECT item_id FROM game.dynamic_items WHERE item_id = ANY($1) AND NOT mutation_disabled ORDER BY item_id FOR UPDATE), changed AS (UPDATE game.dynamic_items d SET mutation_disabled = true FROM targets t WHERE d.item_id = t.item_id AND NOT d.mutation_disabled RETURNING d.item_id) SELECT item_id FROM changed ORDER BY item_id",
        &[&items],
    ).await?.iter().map(|row| row.get("item_id")).collect())
}

/// Restore source type in place without changing custody, singleton or condition.
pub async fn restore_source_type(ex: &(impl Executor + ?Sized), item: i64, expected_result: i32, source: i32) -> Result<bool, crate::Error> {
    Ok(ex.execute(
        "UPDATE game.items i SET type_id = $3 WHERE i.item_id = $1 AND i.type_id = $2 AND NOT i.online AND i.jump_clone_id IS NULL AND EXISTS (SELECT 1 FROM game.dynamic_items d WHERE d.item_id = i.item_id AND d.result_type_id = $2 AND d.source_type_id = $3)",
        &[&item, &expected_result, &source],
    ).await? != 0)
}

/// Remove provenance and its cascading raw modifiers after clearing owned bases.
pub async fn remove(ex: &(impl Executor + ?Sized), item: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("DELETE FROM game.dynamic_items WHERE item_id = $1", &[&item]).await? != 0)
}
