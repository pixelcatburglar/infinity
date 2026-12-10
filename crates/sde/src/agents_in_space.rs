//! Startup-only space-agent type and scene metadata from `sde_native.agentsinspace`.
//! Mirrors `eveagent/data.py` and the `menusvc.py` type dogma `agentID` lookup.
//! Coordinates and scene entities are server-owned durable state, not static data here.
use std::collections::HashMap;
use crate::{map::Map, types::Types};

/// SDE dgmAttributeTypes `agentID`, read by the client's conversation menu.
pub const ATTR_AGENT_ID: i32 = 840;

#[derive(Clone, Copy, Debug)]
pub struct AgentInSpace {
    pub agent_id: i64,
    pub solar_system_id: i64,
    pub type_id: i32,
    pub dungeon_id: Option<i32>,
    pub spawn_point_id: Option<i32>,
}

#[derive(Default)]
pub struct AgentsInSpace {
    agents: Vec<AgentInSpace>,
    by_agent: HashMap<i64, usize>,
    by_system: HashMap<i64, Vec<usize>>,
}

impl AgentsInSpace {
    pub fn from_rows(mut agents: Vec<AgentInSpace>, types: &Types, map: &Map) -> anyhow::Result<Self> {
        agents.sort_unstable_by_key(|agent| agent.agent_id);
        let mut result = Self { agents, ..Self::default() };
        for (index, agent) in result.agents.iter().enumerate() {
            anyhow::ensure!(agent.agent_id > 0, "invalid space agent ID {}", agent.agent_id);
            anyhow::ensure!(types.get(agent.type_id).is_some(), "space agent {} has unknown type {}", agent.agent_id, agent.type_id);
            anyhow::ensure!(map.system(agent.solar_system_id).is_some(), "space agent {} has unknown system {}", agent.agent_id, agent.solar_system_id);
            if let Some(id) = types.attribute(agent.type_id, ATTR_AGENT_ID) {
                anyhow::ensure!(id == agent.agent_id as f64, "space agent {} type {} has mismatched dogma agentID {id}", agent.agent_id, agent.type_id);
            }
            anyhow::ensure!(result.by_agent.insert(agent.agent_id, index).is_none(), "duplicate space agent {}", agent.agent_id);
            result.by_system.entry(agent.solar_system_id).or_default().push(index);
        }
        Ok(result)
    }

    pub fn get(&self, agent_id: i64) -> Option<&AgentInSpace> {
        self.by_agent.get(&agent_id).map(|&index| &self.agents[index])
    }

    /// Stable agent-ID order also supplies deterministic placement within a scene.
    pub fn in_system(&self, solar_system_id: i64) -> impl Iterator<Item = &AgentInSpace> {
        self.by_system.get(&solar_system_id).into_iter().flatten().map(|&index| &self.agents[index])
    }
}

#[cfg(test)] mod tests;
