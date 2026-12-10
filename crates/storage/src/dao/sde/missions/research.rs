//! Startup research projections for `eve/client/script/ui/shared/agent/agents.py`.
//! Native NPC character skills supply research fields; typed inventory and dogma
//! supply published datacore requiredSkill1 mappings. Runtime research is excluded.

use crate::Executor;
use infinity_core::consts::dogma::ATTR_REQUIRED_SKILL_1;
use infinity_sde::missions::research::{AgentSkills, Datacore};
use tokio_postgres::Row;

/// `appConst.agentTypeResearchAgent` (native NPC `agent.agentType`).
const RESEARCH_AGENT: i32 = 4;
/// `inventorycommon/const.py:groupDatacores`, SDE inventory group.
const GROUP_DATACORES: i32 = 333;

fn agent_from_row(row: &Row) -> AgentSkills {
    AgentSkills { agent_id: row.get("agent_id"), skills: row.get("skills") }
}

pub async fn agents(ex: &(impl Executor + ?Sized)) -> Result<Vec<AgentSkills>, crate::Error> {
    Ok(ex.query("SELECT n.key::bigint AS agent_id,
        ARRAY(SELECT (s.value->>'typeID')::int FROM jsonb_array_elements(n.data->'skills') s(value)) AS skills
        FROM sde_native.npccharacters n WHERE (n.data->'agent'->>'agentType')::int = $1
        ORDER BY n.key::bigint", &[&RESEARCH_AGENT]).await?.iter().map(agent_from_row).collect())
}

fn datacore_from_row(row: &Row) -> Datacore {
    Datacore { skill_type_id: row.get("skill_type_id"), type_id: row.get("type_id") }
}

/// The read-model constructor intersects these mappings with actual agent skills.
/// Published datacores for science fields no research agent offers are not indexed.
pub async fn datacores(ex: &(impl Executor + ?Sized)) -> Result<Vec<Datacore>, crate::Error> {
    Ok(ex.query("SELECT a.value::int AS skill_type_id, t.type_id
        FROM sde.inv_types t JOIN sde.type_attributes a ON a.type_id = t.type_id
        WHERE t.group_id = $1 AND t.published AND a.attribute_id = $2
        ORDER BY a.value, t.type_id", &[&GROUP_DATACORES, &ATTR_REQUIRED_SKILL_1])
        .await?.iter().map(datacore_from_row).collect())
}
