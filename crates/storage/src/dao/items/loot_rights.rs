//! Loot sharing rights persisted on one positioned root item in
//! `game.loot_rights`: the frozen owner/corporation/fleet team a producer
//! captured, the abandoned flag and its optimistic-concurrency revision.
//! The row dies with its root through the item cascade; a replacement root
//! receives the same row by `move_root` before the old root is deleted.
//! Policy, transactions, refusals, notifications and World are caller concerns.

use crate::Executor;
use crate::Error;

/// The frozen sharing team of one loot root: the producer's chosen owner
/// plus its real corporation and fleet at capture time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LootRights {
    pub owner: i64,
    pub corporation: Option<i64>,
    pub fleet: Option<i64>,
    pub abandoned: bool,
}

/// Stored rights plus the optimistic-concurrency revision.
pub struct StoredRights {
    pub rights: LootRights,
    pub revision: i64,
}

fn stored(row: &tokio_postgres::Row) -> StoredRights {
    StoredRights {
        rights: LootRights {
            owner: row.get("rights_owner_id"),
            corporation: row.get("corporation_id"),
            fleet: row.get("fleet_id"),
            abandoned: row.get("abandoned"),
        },
        revision: row.get("revision"),
    }
}

/// One positioned root row joined with its rights row when present.
pub struct PositionedRoot {
    pub item_id: i64,
    pub type_id: i32,
    pub owner_id: i64,
    /// The containing system the root is positioned in.
    pub location_id: i64,
    /// Scene position of the root: cold loading restores the debris ball
    /// here.
    pub pos: [f64; 3],
    /// No content rows under this root.
    pub empty: bool,
    pub rights: Option<StoredRights>,
}

fn positioned(row: &tokio_postgres::Row) -> PositionedRoot {
    let rights = row.get::<_, Option<i64>>("rights_owner_id").map(|owner| LootRights {
        owner,
        corporation: row.get("corporation_id"),
        fleet: row.get("fleet_id"),
        abandoned: row.get("abandoned"),
    });
    PositionedRoot {
        item_id: row.get("item_id"),
        type_id: row.get("type_id"),
        owner_id: row.get("owner_id"),
        location_id: row.get("location_id"),
        pos: [row.get("x"), row.get("y"), row.get("z")],
        empty: row.get("empty"),
        rights: rights.map(|rights| StoredRights { rights, revision: row.get("revision") }),
    }
}

const POSITIONED: &str =
    "SELECT i.item_id, i.type_id, i.owner_id, i.location_id, i.x, i.y, i.z, \
     r.rights_owner_id, r.corporation_id, r.fleet_id, r.abandoned, r.revision, \
     (SELECT COUNT(*) FROM game.items c WHERE c.location_id = i.item_id AND c.jump_clone_id IS NULL) = 0 AS empty \
     FROM game.items i LEFT JOIN game.loot_rights r ON r.root_item_id = i.item_id \
     WHERE i.jump_clone_id IS NULL AND i.singleton AND i.quantity = 1 \
     AND i.x IS NOT NULL AND i.y IS NOT NULL AND i.z IS NOT NULL";

/// The rights row of one root. `None` means no metadata row, never
/// "rights granted"; the caller separately verifies the real root.
pub async fn get(ex: &(impl Executor + ?Sized), root: i64) -> Result<Option<StoredRights>, Error> {
    Ok(ex.query_opt(
        "SELECT rights_owner_id, corporation_id, fleet_id, abandoned, revision \
         FROM game.loot_rights WHERE root_item_id = $1", &[&root]).await?
        .as_ref().map(stored))
}

/// Insert the complete captured rights row at initial revision. A duplicate
/// row or foreign-key failure is an error; the real producer owns the
/// transaction and never silently overwrites an existing row.
pub async fn insert(ex: &(impl Executor + ?Sized), root: i64, rights: &LootRights) -> Result<(), Error> {
    ex.execute(
        "INSERT INTO game.loot_rights (root_item_id, rights_owner_id, corporation_id, fleet_id, abandoned, revision) \
         VALUES ($1, $2, $3, $4, $5, 0)",
        &[&root, &rights.owner, &rights.corporation, &rights.fleet, &rights.abandoned]).await?;
    Ok(())
}

/// One guarded false→true transition matching root, expected revision and
/// not-abandoned, returning the changed row. `None` is no transition
/// (missing, stale revision or already abandoned); the service re-reads
/// under its existing locks to distinguish an authorized idempotent result
/// from a refusal. Revision overflow surfaces as an error and rolls back.
pub async fn abandon(ex: &(impl Executor + ?Sized), root: i64, expected_revision: i64) -> Result<Option<StoredRights>, Error> {
    Ok(ex.query_opt(
        "UPDATE game.loot_rights SET abandoned = true, revision = revision + 1 \
         WHERE root_item_id = $1 AND revision = $2 AND NOT abandoned \
         RETURNING rights_owner_id, corporation_id, fleet_id, abandoned, revision",
        &[&root, &expected_revision]).await?
        .as_ref().map(stored))
}

/// Move the metadata row's root key to the verified replacement in the same
/// transaction, preserving every rights field and revision. A missing old
/// row is the legitimate legacy case and leaves the new root without
/// invented rights; an existing destination row is a uniqueness error.
pub async fn move_root(ex: &(impl Executor + ?Sized), old: i64, new: i64) -> Result<(), Error> {
    if old == new { return Ok(()); }
    ex.execute("UPDATE game.loot_rights SET root_item_id = $2 WHERE root_item_id = $1", &[&old, &new]).await?;
    Ok(())
}

/// One positioned root by ID under a row lock, with its rights row when
/// present. The abandon transaction locks and re-validates the root the
/// caller named before any guarded update.
pub async fn root(ex: &(impl Executor + ?Sized), id: i64) -> Result<Option<PositionedRoot>, Error> {
    Ok(ex.query_opt(&format!("{POSITIONED} AND i.item_id = $1 FOR UPDATE OF i"), &[&id]).await?
        .as_ref().map(positioned))
}

/// Lock the complete requested root set once in ascending item order. Missing
/// or non-positioned rows are omitted; callers reject an incomplete batch.
pub async fn roots_for_update(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<Vec<PositionedRoot>, Error> {
    if ids.is_empty() { return Ok(Vec::new()); }
    let rows = ex.query(&format!("{POSITIONED} AND i.flag_id = 0 AND i.item_id = ANY($1) ORDER BY i.item_id FOR UPDATE OF i"), &[&ids]).await?;
    Ok(rows.iter().map(positioned).collect())
}

/// Every positioned singleton root in one system with its rights row.
/// Cold loading reads them once; the service filters the applicable groups
/// from static data.
pub async fn positioned_roots(ex: &(impl Executor + ?Sized), system: i64) -> Result<Vec<PositionedRoot>, Error> {
    let rows = ex.query(&format!("{POSITIONED} AND i.location_id = $1 ORDER BY i.item_id"), &[&system]).await?;
    Ok(rows.iter().map(positioned).collect())
}

