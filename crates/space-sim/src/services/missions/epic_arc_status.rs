//! Read-only epic-arc agent availability for the selected character and agent ID.
//! `eve/client/script/ui/station/agents/agentUtil.py:IsAgentAvailable` and
//! `GetAgentUnavailableReason`, and `eve/client/script/ui/shared/dockedUI/agents.py:
//! find_available_and_unavailable_agents` consume a boolean. Uses retail agents,
//! loaded SDE arc steps and the character's persisted missions and progress.
//! Replay and recovery rules are unchanged.
use super::*;

pub(super) async fn dispatch(c: &Client, call: &Call<'_>) -> Option<CallResult> {
    if call.method != "AgentHasEpicMissionsForCharacter" { return None; }
    Some(async {
        let agent_id = call.args.first().and_then(Value::as_int)
            .ok_or_else(|| infinity_service::call::notify_error(messages::missions::AGENT_REQUIRED))?;
        let character = c.session.int("charid").ok_or_else(|| infinity_service::call::notify_error(messages::missions::CHARACTER_REQUIRED))?;
        infinity_social::missions::epic_arc_status::available(&c.db, &c.sde, character, agent_id, agent(agent_id).is_some()).await
    }.await)
}

#[cfg(all(test, feature = "tests-content"))]
mod tests;
