//! Epic-arc availability using loaded mission steps and persisted mission progress.
//! Mirrors agentUtil.IsAgentAvailable; replay and recovery policy are unchanged.
use super::{STATE_OFFERED, STATE_ACCEPTED, mechanics::{is_arc_agent, missions_of, next_arc_step}};
use infinity_service::call::CallResult;
use infinity_storage::Executor;
use infinity_sde::Sde;
use marshal::Value;

pub async fn available(db: &(impl Executor + ?Sized), sde: &Sde, character: i64, agent_id: i64, known_agent: bool) -> CallResult {
    if !known_agent || !is_arc_agent(sde, agent_id).await? { return Ok(Value::Bool(false)); }
    if missions_of(db, sde, character, Some(agent_id)).await?.iter().any(|m| m.arc_id.is_some() && (m.state == STATE_OFFERED || m.state == STATE_ACCEPTED)) {
        return Ok(Value::Bool(true));
    }
    Ok(Value::Bool(next_arc_step(db, sde, character, agent_id).await?.is_some()))
}
