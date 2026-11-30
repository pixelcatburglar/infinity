//! Physical hull player-kill counts in `game.ship_kill_counts`.
//! The ship service supplies the client `shipKillCounter` protocol and destiny
//! slim items. Counts follow the item, not its owner; repackaging clears the
//! row inside `items::fitting::repackage`, real item deletion cascades, and
//! transactions and authorization are caller concerns.
//! This DAO does not emit notifications or apply bay configuration policy.
use crate::Executor;
use tokio_postgres::Row;

struct KillCount { player_kills: i64 }
impl KillCount { fn from_row(row: &Row) -> Self { Self { player_kills: row.get("player_kills") } } }

/// Write the player-kill count of an already locked and authorized hull;
/// the caller holds the hull row lock until commit and checked `count >= 0`.
/// There is no getter: reads join this table inside `items::ship_appearance`.
pub async fn set_player_kills(ex: &(impl Executor + ?Sized), ship: i64, count: i64) -> Result<i64, crate::Error> {
    Ok(KillCount::from_row(&ex.query_one("INSERT INTO game.ship_kill_counts (ship_item_id,player_kills) VALUES ($1,$2) ON CONFLICT (ship_item_id) DO UPDATE SET player_kills=EXCLUDED.player_kills RETURNING player_kills", &[&ship, &count]).await?).player_kills)
}

/// Result of checking the original physical hull lifetime under its item lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Increment { Applied { before: i64, after: i64 }, AtLimit, Ineligible }

pub async fn increment_for_assembly(
    ex: &(impl Executor + ?Sized), ship: i64, type_id: i32, assembly: std::num::NonZeroI64,
    locks: &crate::dao::items::parent_locks::LockedItems<'_>,
) -> Result<Increment, crate::Error> {
    if !locks.has_update_intent(ship) {
        return Err(crate::Error::InvalidItemLockRequest("killmark candidate lacks update intent"));
    }
    if !locks.is_write_locked(ship) { return Ok(Increment::Ineligible); }
    let assembly = assembly.get();
    let row = ex.query_opt(
        "WITH candidate AS MATERIALIZED (\
           SELECT i.item_id, COALESCE(k.player_kills,0::bigint) AS prior_count \
           FROM game.items i LEFT JOIN game.ship_kill_counts k ON k.ship_item_id=i.item_id \
           WHERE i.item_id=$1 AND i.type_id=$2 AND i.ship_assembly_id=$3 AND i.singleton AND i.quantity=1 \
             AND i.jump_clone_id IS NULL AND i.brain_slot IS NULL AND i.brain_activated_at IS NULL \
             AND i.brain_expires_at IS NULL AND i.brain_effect_ids IS NULL\
         ), changed AS (\
           INSERT INTO game.ship_kill_counts AS current_count(ship_item_id,player_kills) \
           SELECT item_id,1 FROM candidate WHERE prior_count<$4 \
           ON CONFLICT (ship_item_id) DO UPDATE SET player_kills=current_count.player_kills+1 \
             WHERE current_count.player_kills<$4 RETURNING player_kills\
         ) SELECT candidate.prior_count, changed.player_kills AS updated_count FROM candidate LEFT JOIN changed ON true",
        &[&ship, &type_id, &assembly, &i64::MAX],
    ).await?;
    let Some(row) = row else { return Ok(Increment::Ineligible); };
    let before: i64 = row.get("prior_count");
    let after: Option<i64> = row.get("updated_count");
    match after {
        Some(after) => Ok(Increment::Applied { before, after }),
        None if before == i64::MAX => Ok(Increment::AtLimit),
        None => Err(crate::Error::Progress(anyhow::anyhow!("killmark count changed without its item lock"))),
    }
}

