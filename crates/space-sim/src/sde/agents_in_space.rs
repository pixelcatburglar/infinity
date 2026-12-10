//! Startup loading of space-agent metadata for `eveagent/data.py` navigation.
//! Reads native agentsinspace once; validates types, systems and present dogma agentID.
//! Persistent coordinates and runtime scene publication belong to the mission services.
use crate::db::Db;
use infinity_sde::{agents_in_space::AgentsInSpace, map::Map, types::Types};

pub async fn load(db: &Db, types: &Types, map: &Map) -> anyhow::Result<AgentsInSpace> {
    AgentsInSpace::from_rows(infinity_storage::dao::sde::agents_in_space::load(db).await?, types, map)
}
