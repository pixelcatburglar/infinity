//! Crimewatch security, location, safety level and attacker corporation
//! persistence in `game.characters`.
//! This DAO has no direct client mirror or wire contract; the owning service handles those.
//! Policy, transactions and notifications are not handled here.

use crate::Executor;
use tokio_postgres::Row;

struct Security {
    security_status: f64,
    deleted: bool,
}

impl Security {
    fn from_row(r: &Row) -> Self {
        Self { security_status: r.get("security_status"), deleted: r.get("deleted") }
    }
}

struct Corporation {
    corporation_id: i64,
}

impl Corporation {
    fn from_row(r: &Row) -> Self {
        Self { corporation_id: r.get("corporation_id") }
    }
}

struct Safety {
    safety_level: i64,
}

impl Safety {
    fn from_row(r: &Row) -> Self {
        Self { safety_level: r.get("safety_level") }
    }
}

/// The stored security and whether the character row is deleted.
pub async fn security(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<Option<(f64, bool)>, crate::Error> {
    let row = ex.query_opt("SELECT security_status, deleted FROM game.characters WHERE character_id = $1", &[&char_id]).await?;
    Ok(row.as_ref().map(|r| { let row = Security::from_row(r); (row.security_status, row.deleted) }))
}

pub async fn shift_security(ex: &(impl Executor + ?Sized), char_id: i64, fraction: f64, toward: f64) -> Result<f64, crate::Error> {
    let row = ex.query_one(
        "UPDATE game.characters SET security_status = GREATEST(-10, LEAST(10, security_status + ($3 - security_status) * $2))
             WHERE character_id = $1 RETURNING security_status",
        &[&char_id, &fraction, &toward],
    ).await?;
    Ok(row.get("security_status"))
}

/// Replace a character's security status exactly.
pub async fn set_security(ex: &(impl Executor + ?Sized), char_id: i64, value: f64) -> Result<f64, crate::Error> {
    let row = ex.query_one(
        "UPDATE game.characters SET security_status = $2 WHERE character_id = $1 RETURNING security_status",
        &[&char_id, &value],
    ).await?;
    Ok(row.get("security_status"))
}

pub async fn corporation(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<Option<i64>, crate::Error> {
    let row = ex.query_opt("SELECT corporation_id FROM game.characters WHERE character_id = $1", &[&char_id]).await?;
    Ok(row.as_ref().map(|r| Corporation::from_row(r).corporation_id))
}

/// Persisted safety level of one live character; `None` when the row is
/// missing or deleted.
pub async fn safety(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<i64>, crate::Error> {
    let row = ex.query_opt("SELECT safety_level FROM game.characters WHERE character_id = $1 AND NOT deleted", &[&character]).await?;
    Ok(row.as_ref().map(|r| Safety::from_row(r).safety_level))
}

/// Replace the safety level in one guarded write, returning the stored
/// value; `None` when no live row matches. The 0..2 enum domain is the
/// column's CHECK constraint.
pub async fn set_safety(ex: &(impl Executor + ?Sized), character: i64, level: i64) -> Result<Option<i64>, crate::Error> {
    let row = ex.query_opt(
        "UPDATE game.characters SET safety_level = $2 WHERE character_id = $1 AND NOT deleted RETURNING safety_level",
        &[&character, &level],
    ).await?;
    Ok(row.as_ref().map(|r| Safety::from_row(r).safety_level))
}
