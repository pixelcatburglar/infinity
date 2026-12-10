//! Durable, non-inventory agent scene entities and shared placement anchors.
//! `agentContentPiece.py:WarpToAgent` and `agentDialogueUtil.py:LocationWrapper`
//! consume the owning services; this DAO only reads/writes `game.space_agent_locations`
//! and `game.space_agent_scenes`. Callers generate candidates before their transaction,
//! derive offsets from the winning anchor, and publish entities only after commit.
use crate::{Error, Executor};
use infinity_core::vector::V3;
use tokio_postgres::Row;

#[derive(Clone, Debug)]
pub struct Location {
    pub agent_id: i64,
    pub item_id: i64,
    pub solar_system_id: i64,
    pub pos: V3,
}

impl Location {
    fn from_row(row: &Row) -> Self {
        Self { agent_id: row.get("agent_id"), item_id: row.get("item_id"),
            solar_system_id: row.get("solar_system_id"), pos: [row.get("x"), row.get("y"), row.get("z")] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneKey {
    pub solar_system_id: i64,
    pub dungeon_id: Option<i32>,
    pub spawn_point_id: Option<i32>,
}

#[derive(Clone, Debug)]
pub struct Scene {
    pub key: SceneKey,
    pub pos: V3,
}

impl Scene {
    fn from_row(row: &Row) -> Self {
        Self { key: SceneKey { solar_system_id: row.get("solar_system_id"),
            dungeon_id: row.get("dungeon_id"), spawn_point_id: row.get("spawn_point_id") },
            pos: [row.get("x"), row.get("y"), row.get("z")] }
    }
}

pub async fn get(ex: &(impl Executor + ?Sized), agent_id: i64) -> Result<Option<Location>, Error> {
    Ok(ex.query_opt("SELECT agent_id, item_id, solar_system_id, x, y, z
        FROM game.space_agent_locations WHERE agent_id = $1", &[&agent_id]).await?.as_ref().map(Location::from_row))
}

pub async fn list_for_system(ex: &(impl Executor + ?Sized), solar_system_id: i64) -> Result<Vec<Location>, Error> {
    Ok(ex.query("SELECT agent_id, item_id, solar_system_id, x, y, z
        FROM game.space_agent_locations WHERE solar_system_id = $1 ORDER BY agent_id", &[&solar_system_id])
        .await?.iter().map(Location::from_row).collect())
}

pub async fn scene(ex: &(impl Executor + ?Sized), key: SceneKey) -> Result<Option<Scene>, Error> {
    Ok(ex.query_opt("SELECT solar_system_id, dungeon_id::integer AS dungeon_id,
        spawn_point_id::integer AS spawn_point_id, x, y, z FROM game.space_agent_scenes
        WHERE solar_system_id = $1 AND dungeon_id IS NOT DISTINCT FROM $2
        AND spawn_point_id IS NOT DISTINCT FROM $3",
        &[&key.solar_system_id, &key.dungeon_id.map(i64::from), &key.spawn_point_id.map(i64::from)])
        .await?.as_ref().map(Scene::from_row))
}

/// A separate read after INSERT sees the committed winner even when the INSERT
/// snapshot preceded another transaction's commit. NULL scene components compare equally.
pub async fn ensure_scene(ex: &(impl Executor + ?Sized), key: SceneKey, candidate: V3) -> Result<Scene, Error> {
    ex.execute("INSERT INTO game.space_agent_scenes (solar_system_id, dungeon_id, spawn_point_id, x, y, z)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (solar_system_id, dungeon_id, spawn_point_id) DO NOTHING",
        &[&key.solar_system_id, &key.dungeon_id.map(i64::from), &key.spawn_point_id.map(i64::from),
          &candidate[0], &candidate[1], &candidate[2]]).await?;
    scene(ex, key).await?.ok_or(Error::StaleSnapshot("space agent scene disappeared after insertion"))
}

/// Never overwrite an existing destination or allocate a tradable item row.
/// A conflicting agent retains its item ID and coordinates; static system drift is refused.
pub async fn insert_if_absent(ex: &(impl Executor + ?Sized), agent_id: i64, solar_system_id: i64, pos: V3) -> Result<Location, Error> {
    ex.execute("INSERT INTO game.space_agent_locations (agent_id, solar_system_id, x, y, z)
        VALUES ($1, $2, $3, $4, $5) ON CONFLICT (agent_id) DO NOTHING",
        &[&agent_id, &solar_system_id, &pos[0], &pos[1], &pos[2]]).await?;
    let location = get(ex, agent_id).await?
        .ok_or(Error::StaleSnapshot("space agent location disappeared after insertion"))?;
    if location.solar_system_id != solar_system_id {
        return Err(Error::StaleSnapshot("space agent location belongs to a different system"));
    }
    Ok(location)
}

/// Remove only the exact entity owned by the caller's cleanup operation.
pub async fn remove_location(ex: &(impl Executor + ?Sized), agent_id: i64, item_id: i64) -> Result<bool, Error> {
    Ok(ex.execute("DELETE FROM game.space_agent_locations WHERE agent_id = $1 AND item_id = $2",
        &[&agent_id, &item_id]).await? == 1)
}

/// Conservatively retain anchors while any durable agent destination uses this system.
pub async fn remove_scene_if_empty(ex: &(impl Executor + ?Sized), key: SceneKey) -> Result<bool, Error> {
    Ok(ex.execute("DELETE FROM game.space_agent_scenes WHERE solar_system_id = $1
        AND dungeon_id IS NOT DISTINCT FROM $2 AND spawn_point_id IS NOT DISTINCT FROM $3
        AND NOT EXISTS (SELECT 1 FROM game.space_agent_locations WHERE solar_system_id = $1)",
        &[&key.solar_system_id, &key.dungeon_id.map(i64::from), &key.spawn_point_id.map(i64::from)]).await? == 1)
}
