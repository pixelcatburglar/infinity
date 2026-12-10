//! Immutable research fields for `eve/client/script/ui/shared/agent/agents.py`.
//! Startup rows project type-4 NPC skills and published datacore requiredSkill1
//! dogma. Only fields offered by research agents with a matching datacore remain;
//! contracts, skill levels and research points are runtime state, not stored here.

pub struct AgentSkills {
    pub agent_id: i64,
    pub skills: Vec<i32>,
}

pub struct Datacore {
    pub skill_type_id: i32,
    pub type_id: i32,
}

#[derive(Default)]
pub struct Research {
    agents: Vec<AgentSkills>,
    datacores: Vec<Datacore>,
}

impl Research {
    /// Consume startup projections, retaining only redeemable agent fields.
    /// Skill order is numeric and stable across reloads for dialogue action indices.
    pub fn from_rows(mut agents: Vec<AgentSkills>, mut datacores: Vec<Datacore>) -> Self {
        datacores.retain(|core| agents.iter().any(|agent| agent.skills.contains(&core.skill_type_id)));
        datacores.sort_unstable_by_key(|core| core.skill_type_id);
        for agent in &mut agents {
            agent.skills.retain(|skill| datacores.binary_search_by_key(skill, |core| core.skill_type_id).is_ok());
            agent.skills.sort_unstable();
            agent.skills.dedup();
        }
        agents.sort_unstable_by_key(|agent| agent.agent_id);
        Self { agents, datacores }
    }

    pub fn skills(&self, agent_id: i64) -> &[i32] {
        self.agents.binary_search_by_key(&agent_id, |agent| agent.agent_id)
            .ok().map(|index| self.agents[index].skills.as_slice()).unwrap_or(&[])
    }

    pub fn datacore(&self, skill_type_id: i32) -> Option<i32> {
        self.datacores.binary_search_by_key(&skill_type_id, |core| core.skill_type_id)
            .ok().map(|index| self.datacores[index].type_id)
    }

    pub fn agents(&self) -> impl ExactSizeIterator<Item = &AgentSkills> { self.agents.iter() }
    pub fn datacores(&self) -> impl ExactSizeIterator<Item = &Datacore> { self.datacores.iter() }
}

#[cfg(test)] mod tests;
