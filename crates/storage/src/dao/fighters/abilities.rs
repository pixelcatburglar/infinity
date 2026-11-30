//! Slot incarnation/revision fences and canonical per-member resources.

use crate::Executor;

#[derive(Clone, Debug, PartialEq)]
pub struct Ability {
    pub squadron_id: i64,
    pub slot: i16,
    pub incarnation: i64,
    pub revision: i64,
}

impl Ability {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { squadron_id: row.get("squadron_id"), slot: row.get("slot"), incarnation: row.get("incarnation"), revision: row.get("revision") }
    }
}

/// Lock slot fences in slot order after the live members.
pub async fn lock_fences(ex: &(impl Executor + ?Sized), squadron: i64) -> Result<Vec<Ability>, crate::Error> {
    Ok(ex.query("SELECT squadron_id, slot, incarnation, revision FROM game.fighter_ability_states WHERE squadron_id=$1 ORDER BY slot FOR UPDATE", &[&squadron]).await?.iter().map(Ability::from_row).collect())
}

pub async fn insert(ex: &(impl Executor + ?Sized), row: &Ability) -> Result<u64, crate::Error> {
    ex.execute("INSERT INTO game.fighter_ability_states (squadron_id, slot, incarnation, revision) SELECT $1,$2,$3,$4 WHERE EXISTS (SELECT 1 FROM game.fighter_squadrons s WHERE s.item_id=$1)",
        &[&row.squadron_id, &row.slot, &row.incarnation, &row.revision]).await
}

/// Replaces the slot only when both the incarnation and the revision are current.
pub async fn advance(ex: &(impl Executor + ?Sized), row: &Ability) -> Result<Option<Ability>, crate::Error> {
    Ok(ex.query_opt("UPDATE game.fighter_ability_states SET revision=revision+1 WHERE squadron_id=$1 AND slot=$2 AND incarnation=$3 AND revision=$4 AND revision < 9223372036854775807 RETURNING squadron_id, slot, incarnation, revision",
        &[&row.squadron_id, &row.slot, &row.incarnation, &row.revision]).await?.map(|row| Ability::from_row(&row)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberAbility {
    pub squadron_id: i64,
    pub roster_generation: i64,
    pub member_incarnation: i64,
    pub slot: i16,
    pub remaining: Option<i64>,
    pub cooldown_start: Option<i64>,
    pub cooldown_end: Option<i64>,
}

fn member_row(row: &tokio_postgres::Row) -> MemberAbility {
    MemberAbility {
        squadron_id: row.get("squadron_id"), roster_generation: row.get("roster_generation"), member_incarnation: row.get("member_incarnation"),
        slot: row.get("slot"), remaining: row.get("remaining"), cooldown_start: row.get("cooldown_start"), cooldown_end: row.get("cooldown_end"),
    }
}

pub async fn member_states(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64) -> Result<Vec<MemberAbility>, crate::Error> {
    Ok(ex.query("SELECT squadron_id, roster_generation, member_incarnation, slot, remaining, cooldown_start, cooldown_end FROM game.fighter_member_ability_states WHERE squadron_id=$1 AND roster_generation=$2 ORDER BY member_incarnation, slot FOR UPDATE", &[&squadron, &generation]).await?.iter().map(member_row).collect())
}

/// Read-only variant for the client snapshot; never locks a member row.
pub async fn member_states_read(ex: &(impl Executor + ?Sized), squadron: i64, generation: i64) -> Result<Vec<MemberAbility>, crate::Error> {
    Ok(ex.query("SELECT squadron_id, roster_generation, member_incarnation, slot, remaining, cooldown_start, cooldown_end FROM game.fighter_member_ability_states WHERE squadron_id=$1 AND roster_generation=$2 ORDER BY member_incarnation, slot", &[&squadron, &generation]).await?.iter().map(member_row).collect())
}

/// Checkpoint one existing live member slot under its original slot fence.
pub async fn checkpoint_member(
    ex: &(impl Executor + ?Sized), expected: &MemberAbility, wanted: &MemberAbility, fence: &Ability,
) -> Result<Option<MemberAbility>, crate::Error> {
    if expected.squadron_id != wanted.squadron_id || expected.roster_generation != wanted.roster_generation
        || expected.member_incarnation != wanted.member_incarnation || expected.slot != wanted.slot
        || fence.squadron_id != expected.squadron_id || fence.slot != expected.slot {
        return Ok(None);
    }
    Ok(ex.query_opt(
        "UPDATE game.fighter_member_ability_states r SET remaining=$8, cooldown_start=$9, cooldown_end=$10 WHERE r.squadron_id=$1 AND r.roster_generation=$2 AND r.member_incarnation=$3 AND r.slot=$4 AND r.remaining IS NOT DISTINCT FROM $5 AND r.cooldown_start IS NOT DISTINCT FROM $6 AND r.cooldown_end IS NOT DISTINCT FROM $7 AND EXISTS (SELECT 1 FROM game.fighter_ability_states a WHERE a.squadron_id=r.squadron_id AND a.slot=r.slot AND a.incarnation=$11 AND a.revision=$12) AND EXISTS (SELECT 1 FROM game.fighter_members m WHERE m.squadron_id=r.squadron_id AND m.roster_generation=r.roster_generation AND m.member_incarnation=r.member_incarnation) AND NOT EXISTS (SELECT 1 FROM game.fighter_member_losses l WHERE l.squadron_id=r.squadron_id AND l.roster_generation=r.roster_generation AND l.member_incarnation=r.member_incarnation) RETURNING r.squadron_id, r.roster_generation, r.member_incarnation, r.slot, r.remaining, r.cooldown_start, r.cooldown_end",
        &[&expected.squadron_id, &expected.roster_generation, &expected.member_incarnation, &expected.slot,
          &expected.remaining, &expected.cooldown_start, &expected.cooldown_end, &wanted.remaining,
          &wanted.cooldown_start, &wanted.cooldown_end, &fence.incarnation, &fence.revision],
    ).await?.map(|row| MemberAbility {
        squadron_id: row.get("squadron_id"), roster_generation: row.get("roster_generation"),
        member_incarnation: row.get("member_incarnation"), slot: row.get("slot"),
        remaining: row.get("remaining"), cooldown_start: row.get("cooldown_start"), cooldown_end: row.get("cooldown_end"),
    }))
}

pub async fn insert_member_states(ex: &(impl Executor + ?Sized), rows: &[MemberAbility]) -> Result<u64, crate::Error> {
    let squadron: Vec<_> = rows.iter().map(|row| row.squadron_id).collect();
    let generation: Vec<_> = rows.iter().map(|row| row.roster_generation).collect();
    let member: Vec<_> = rows.iter().map(|row| row.member_incarnation).collect();
    let slot: Vec<_> = rows.iter().map(|row| row.slot).collect();
    let remaining: Vec<_> = rows.iter().map(|row| row.remaining).collect();
    let start: Vec<_> = rows.iter().map(|row| row.cooldown_start).collect();
    let end: Vec<_> = rows.iter().map(|row| row.cooldown_end).collect();
    ex.execute("INSERT INTO game.fighter_member_ability_states (squadron_id, roster_generation, member_incarnation, slot, remaining, cooldown_start, cooldown_end) SELECT * FROM unnest($1::bigint[], $2::bigint[], $3::bigint[], $4::smallint[], $5::bigint[], $6::bigint[], $7::bigint[])", &[&squadron, &generation, &member, &slot, &remaining, &start, &end]).await
}
