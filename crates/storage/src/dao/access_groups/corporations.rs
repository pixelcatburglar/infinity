//! Persistent default corporation groups and their live roster projection.
//! Mirrors ownerGroupManager corp-owned groups; uses the current corporation and
//! character rows, with the shared effective-role expression (including titles
//! and CEO-election restrictions). No roster or role snapshot is persisted.
use super::{Group, Member};
use crate::{Executor, Error};
use crate::dao::characters::roles::EFFECTIVE_ROLES_SQL;

/// Lazily ensure the selected character's current live player corporation group.
/// The partial unique index preserves the same group identity across reads and restarts.
pub async fn ensure(ex: &(impl Executor + ?Sized), character: i64) -> Result<(), Error> {
    use infinity_core::consts::{MIN_PLAYER_CORPORATION_ID, MAX_PLAYER_CORPORATION_ID};
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!(
        "INSERT INTO game.access_groups (creator_id, name, description)
        SELECT co.corporation_id, co.name, '' FROM game.characters ch
        JOIN game.corporations co ON co.corporation_id = ch.corporation_id AND NOT co.deleted
        WHERE ch.character_id = $1 AND NOT ch.deleted
          AND co.corporation_id BETWEEN {MIN_PLAYER_CORPORATION_ID} AND {MAX_PLAYER_CORPORATION_ID}
          AND NOT EXISTS (SELECT 1 FROM game.access_groups g WHERE g.creator_id = co.corporation_id)
        ON CONFLICT (creator_id) WHERE creator_id BETWEEN {MIN_PLAYER_CORPORATION_ID} AND {MAX_PLAYER_CORPORATION_ID} DO NOTHING"));
    ex.execute(SQL.as_str(), &[&character]).await?;
    Ok(())
}

/// Roster is evaluated at the read, never copied to access_group_members.
/// The service supplies protocol membership values; effective director authority
/// (including the active CEO) receives administrator, all other live members member.
pub async fn members(ex: &(impl Executor + ?Sized), corporation: i64, director: i64, admin: i32, member: i32) -> Result<Vec<Member>, Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!(
        "SELECT ch.character_id AS member_id, CASE WHEN ({}) & $2::bigint <> 0 THEN $3::integer ELSE $4::integer END AS membership_type
         FROM game.characters ch JOIN game.corporations co ON co.corporation_id = ch.corporation_id AND NOT co.deleted
         WHERE ch.corporation_id = $1 AND NOT ch.deleted ORDER BY ch.character_id", EFFECTIVE_ROLES_SQL.as_str()));
    Ok(ex.query(SQL.as_str(), &[&corporation, &director, &admin, &member]).await?.iter().map(Member::from_row).collect())
}

/// A canonical corporation group is identified by its creator, not a mutable member row.
pub fn owned(group: &Group) -> bool {
    (infinity_core::consts::MIN_PLAYER_CORPORATION_ID..=infinity_core::consts::MAX_PLAYER_CORPORATION_ID).contains(&group.creator_id)
}
