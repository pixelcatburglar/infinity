//! Member identity and shield checkpoints. A settled incarnation cannot be checkpointed again.

use crate::Executor;

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub squadron_id: i64,
    pub roster_generation: i64,
    pub ordinal: i32,
    pub member_incarnation: i64,
    pub shield: f64,
    pub checkpoint_revision: i64,
}

impl Member {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { squadron_id: row.get("squadron_id"), roster_generation: row.get("roster_generation"), ordinal: row.get("ordinal"), member_incarnation: row.get("member_incarnation"), shield: row.get("shield"), checkpoint_revision: row.get("checkpoint_revision") }
    }
}

pub async fn list(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64) -> Result<Vec<Member>, crate::Error> {
    Ok(ex.query("SELECT squadron_id, roster_generation, ordinal, member_incarnation, shield, checkpoint_revision FROM game.fighter_members WHERE squadron_id=$1 AND roster_generation=$2 ORDER BY ordinal", &[&squadron, &generation]).await?.iter().map(Member::from_row).collect())
}

/// Lock live members in ordinal order after their owning squadron and tube.
pub async fn lock_roster(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64) -> Result<Vec<Member>, crate::Error> {
    Ok(ex.query("SELECT squadron_id, roster_generation, ordinal, member_incarnation, shield, checkpoint_revision FROM game.fighter_members WHERE squadron_id=$1 AND roster_generation=$2 ORDER BY ordinal FOR UPDATE", &[&squadron, &generation]).await?.iter().map(Member::from_row).collect())
}

/// Detect contradictory irreversible receipts for currently live members.
pub async fn live_has_receipts(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64) -> Result<bool, crate::Error> {
    Ok(ex.query_one("SELECT EXISTS (SELECT 1 FROM game.fighter_members m JOIN game.fighter_member_losses l ON l.squadron_id=m.squadron_id AND l.roster_generation=m.roster_generation AND l.member_incarnation=m.member_incarnation WHERE m.squadron_id=$1 AND m.roster_generation=$2) AS present", &[&squadron, &generation]).await?.get("present"))
}

pub async fn insert(ex: &(impl Executor + ?Sized), row: &Member) -> Result<u64, crate::Error> {
    ex.execute("INSERT INTO game.fighter_members (squadron_id, roster_generation, ordinal, member_incarnation, shield, checkpoint_revision) VALUES ($1,$2,$3,$4,$5,$6)",
        &[&row.squadron_id, &row.roster_generation, &row.ordinal, &row.member_incarnation, &row.shield, &row.checkpoint_revision]).await
}

/// Records a non-terminal shield fraction. A matching loss receipt makes this a no-op.
pub async fn checkpoint(ex: &(impl Executor + ?Sized), row: &Member) -> Result<Option<Member>, crate::Error> {
    Ok(ex.query_opt("UPDATE game.fighter_members SET shield=$5, checkpoint_revision=checkpoint_revision+1 WHERE squadron_id=$1 AND roster_generation=$2 AND ordinal=$3 AND member_incarnation=$4 AND checkpoint_revision=$6 AND NOT EXISTS (SELECT 1 FROM game.fighter_member_losses l WHERE l.squadron_id=$1 AND l.roster_generation=$2 AND l.member_incarnation=$4) RETURNING squadron_id, roster_generation, ordinal, member_incarnation, shield, checkpoint_revision",
        &[&row.squadron_id, &row.roster_generation, &row.ordinal, &row.member_incarnation, &row.shield, &row.checkpoint_revision]).await?.map(|row| Member::from_row(&row)))
}


/// Locks one member row. Loss proof compares this identity; it does not invent a row.
pub async fn lock(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64, ordinal: i32) -> Result<Option<Member>, crate::Error> {
    Ok(ex.query_opt("SELECT squadron_id, roster_generation, ordinal, member_incarnation, shield, checkpoint_revision FROM game.fighter_members WHERE squadron_id=$1 AND roster_generation=$2 AND ordinal=$3 FOR UPDATE",
        &[&squadron, &generation, &ordinal]).await?.map(|row| Member::from_row(&row)))
}

/// Member rows outside one captured batch. Zero means this batch is the last.
pub async fn others(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64, ordinals: &[i32]) -> Result<i64, crate::Error> {
    Ok(ex.query_one("SELECT count(*) AS count FROM game.fighter_members WHERE squadron_id=$1 AND roster_generation=$2 AND NOT (ordinal = ANY($3))",
        &[&squadron, &generation, &ordinals]).await?.get("count"))
}

/// Removes one locked member. The receipt remains; the live row does not.
pub async fn remove(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64, ordinal: i32, incarnation: i64, revision: i64) -> Result<u64, crate::Error> {
    ex.execute("DELETE FROM game.fighter_members WHERE squadron_id=$1 AND roster_generation=$2 AND ordinal=$3 AND member_incarnation=$4 AND checkpoint_revision=$5",
        &[&squadron, &generation, &ordinal, &incarnation, &revision]).await
}

/// One checked range reserved on the surviving squadron's high-water fence.
pub struct Issuance {
    pub first: i64,
    pub count: i64,
    pub squadron_revision: i64,
}

pub async fn reserve_incarnations(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64, revision: i64, count: i64) -> Result<Option<Issuance>, crate::Error> {
    if count <= 0 { return Ok(None); }
    Ok(ex.query_opt("WITH baseline AS (
        SELECT s.item_id, GREATEST(s.member_incarnation_high_water,
            COALESCE((SELECT max(m.member_incarnation) FROM game.fighter_members m WHERE m.squadron_id=s.item_id AND m.roster_generation=$2), 0),
            COALESCE((SELECT max(l.member_incarnation) FROM game.fighter_member_losses l WHERE l.squadron_id=s.item_id AND l.roster_generation=$2), 0)) AS high
        FROM game.fighter_squadrons s WHERE s.item_id=$1 AND s.roster_generation=$2 AND s.revision=$3 FOR UPDATE
    ) UPDATE game.fighter_squadrons s SET member_incarnation_high_water=b.high+$4, revision=s.revision+1
      FROM baseline b WHERE s.item_id=b.item_id AND b.high <= 9223372036854775807-$4 AND s.revision < 9223372036854775807
      RETURNING b.high+1 AS first, s.revision AS squadron_revision", &[&squadron, &generation, &revision, &count]).await?.map(|row| Issuance {
        first: row.get("first"), count, squadron_revision: row.get("squadron_revision"),
    }))
}
