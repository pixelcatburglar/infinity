//! Startup projection of `sde_native.agentsinspace` for `eveagent/data.py` consumers.
//! Only scene metadata is read; coordinates and runtime locations are not static data.
use crate::{Error, Executor};
use infinity_sde::agents_in_space::AgentInSpace;

fn from_row(row: &tokio_postgres::Row) -> AgentInSpace {
    AgentInSpace {
        agent_id: row.get("agent_id"),
        solar_system_id: row.get("solar_system_id"),
        type_id: row.get("type_id"),
        dungeon_id: row.get("dungeon_id"),
        spawn_point_id: row.get("spawn_point_id"),
    }
}

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<AgentInSpace>, Error> {
    Ok(ex.query("SELECT (data->>'_key')::bigint AS agent_id,
        (data->>'solarSystemID')::bigint AS solar_system_id,
        (data->>'typeID')::integer AS type_id,
        (data->>'dungeonID')::integer AS dungeon_id,
        (data->>'spawnPointID')::integer AS spawn_point_id
        FROM sde_native.agentsinspace ORDER BY agent_id", &[])
        .await?.iter().map(from_row).collect())
}
