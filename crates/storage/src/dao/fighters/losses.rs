//! Irreversible member-loss business key. A checkpoint must not call this.

use crate::Executor;

#[derive(Clone, Debug, PartialEq)]
pub struct Loss {
    pub squadron_id: i64,
    pub roster_generation: i64,
    pub member_incarnation: i64,
    pub ordinal: i32,
    pub settled_at: i64,
}

pub async fn settle(ex: &(impl Executor + ?Sized), row: &Loss) -> Result<u64, crate::Error> {
    ex.execute("INSERT INTO game.fighter_member_losses (squadron_id, roster_generation, member_incarnation, ordinal, settled_at) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
        &[&row.squadron_id, &row.roster_generation, &row.member_incarnation, &row.ordinal, &row.settled_at]).await
}

pub async fn settled(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64, incarnation: i64) -> Result<bool, crate::Error> {
    Ok(ex.query_opt("SELECT 1 FROM game.fighter_member_losses WHERE squadron_id=$1 AND roster_generation=$2 AND member_incarnation=$3", &[&squadron, &generation, &incarnation]).await?.is_some())
}

/// The durable receipt for one member, including the ordinal it settled.
pub async fn receipt(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64, incarnation: i64) -> Result<Option<Loss>, crate::Error> {
    Ok(ex.query_opt("SELECT squadron_id, roster_generation, member_incarnation, ordinal, settled_at FROM game.fighter_member_losses WHERE squadron_id=$1 AND roster_generation=$2 AND member_incarnation=$3", &[&squadron, &generation, &incarnation]).await?.map(|row| Loss {
        squadron_id: row.get("squadron_id"), roster_generation: row.get("roster_generation"), member_incarnation: row.get("member_incarnation"),
        ordinal: row.get("ordinal"), settled_at: row.get("settled_at"),
    }))
}
