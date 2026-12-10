//! Agent manager service, dialogue and shared objective response encoding.
//! Requesting a new mission checks the pilot's effective standing for the agent's
//! level (standingsvc.GetEffectiveStandingWithAgent): the best of the agent's, its
//! corporation's and its faction's standing after the Diplomacy, Connections or
//! Criminal Connections bonus, refused outright when any of the three is -2 or
//! worse. The bonuses are character attributes read from the pilot's character fit.
//! An offer prices its rewards once, when it is written: Negotiation raises the
//! ISK amount and the agent's division the LP amount, each floored to a whole
//! number saved on the mission. Accepting or completing never re-prices it.
//! Successful acceptance queues an event after the existing state and cargo writes.
//! Courier and trade cargo objectives use packaged item volume from the loaded SDE,
//! matching `agentinteraction/objectivesteps.py`; unsupported mission kinds have no cargo objective.
//! Epic arc journal messages mirror `evemissions.common.epic_arcs_data` and use
//! the loaded SDE journal rows.
//! `WarpToLocation` reads its sixth positional argument as fleet formation settings
//! only when the `fleet` argument is true; single-pilot requests ignore it.
//! Successful opening dialogue journals AgentConversationStarted, not journal reads
//! or later conversation actions. Mission offers journal at their creation transaction.
//! Space-agent navigation and links share committed scene coordinates; career
//! completion is an all-false compatibility query, not career-chain execution.
use infinity_core::time::{filetime_now};
use super::*;
use crate::services::fit::Fit;
use infinity_social::missions::dialogue::{self, actions, last_action, conversation, keywords, briefing_info};

async fn objective_info(c: &Client, m: &Mission) -> Result<Value, CallError> {
    if m.kind == Kind::Kill { return Ok(kill_objective_info(c, m).await); }
    for id in std::iter::once(m.agent_id).chain((m.hand_in_agent() != m.agent_id).then_some(m.hand_in_agent())) {
        if let Some(agent) = agent(id).filter(|a| c.sde.agents_in_space.get(a.id).is_some() && c.sde.map.station(a.station_id).is_none()) {
            space_agents::ensure(c, agent).await?;
        }
    }
    dialogue::objective_info(&c.db, &c.sde, infinity_service::identity::Identity::from_session(&c.session), m, agent).await
}
async fn kill_objective_info(c: &Client, m: &Mission) -> Value {
    dialogue::kill_objective_info(m, objective_done(c, m).await)
}
async fn view(c: &Client, m: &Mission, agent: &Agent) -> Result<(Value, Value), CallError> {
    let done = if m.state == STATE_OFFERED { false } else { ready(c, m, agent).await? };
    dialogue::view(&c.sde, m, done).await
}
// ---------------------------------------------------------------- client shapes


async fn do_action(c: &mut Client, agent: &Agent, action: Option<i64>) -> CallResult {
    if agent.type_id == research::AGENT_TYPE_RESEARCH {
        return research::do_action(c, agent, action).await;
    }
    c.research_cancel_confirmation = None;
    let none = || last_action(false, false, false);
    // Talk-to-agent and courier missions another agent gave us, handed in here.
    let mut delivery = None;
    for m in missions_of(c, None).await? {
        if m.agent_id != agent.id && ready(c, &m, agent).await? {
            delivery = Some(m);
            break;
        }
    }
    if let Some(m) = delivery {
        if action == Some(ACT_DELIVER) {
            finish(c, &m, agent, None).await?;
            let s = dialogue::says(&c.sde, &m, "messages.mission.completed.agentsays", messages::MISSION_WELL_DONE).await?;
            return conversation(s, actions(&[(ACT_REQUEST, BTN_REQUEST)]), last_action(true, false, false));
        }
        if matches!(action, None | Some(ACT_REQUEST)) {
            return conversation(Value::unicode(messages::MISSION_WAITING_FOR_PILOT), actions(&[(ACT_DELIVER, BTN_COMPLETE)]), none());
        }
    }
    let arc_agent = is_arc_agent(c, agent.id).await?;
    if agent.type_id != AGENT_TYPE_BASIC && !arc_agent {
        return conversation(Value::unicode(messages::NO_MISSION_AVAILABLE), Value::list([]), none());
    }
    let current = mission_with(c, agent.id).await?;
    match (action, current) {
        (None, None) => conversation(Value::unicode(messages::MISSION_GREETING_WITH_WORK), actions(&[(ACT_REQUEST, BTN_REQUEST)]), none()),
        (None, Some(_)) => conversation(Value::unicode(messages::MISSION_INCOMPLETE), actions(&[(ACT_VIEW, BTN_VIEW)]), none()),
        (Some(ACT_REQUEST), None) if arc_agent => {
            let Some(step) = next_arc_step(c, agent.id).await? else {
                return conversation(Value::unicode(messages::NO_CURRENT_MISSION), Value::list([]), none());
            };
            let me = c.session.int("charid").unwrap_or(0);
            let at = filetime_now();
            let fit = Fit::load_character_at(&c.db, c.sde.clone(), me, at).await?;
            offer_arc(c, agent, step, &fit.dogma, at).await?;
            c.notify("OnAgentMissionChange", vec![Value::str("offered"), Value::Int(agent.id)]);
            let m = mission_with(c, agent.id).await?.ok_or_else(|| CallError::Internal(anyhow::anyhow!("offer vanished")))?;
            let (s, a) = view(c, &m, agent).await?;
            conversation(s, a, none())
        }
        (Some(ACT_REQUEST), None) => {
            let me = c.session.int("charid").unwrap_or(0);
            let at = filetime_now();
            let fit = Fit::load_character_at(&c.db, c.sde.clone(), me, at).await?;
            if let Some(text) = infinity_social::missions::mechanics::access_refusal(&c.db, &fit.dogma, me, agent).await? {
                return conversation(Value::unicode(text), Value::list([]), none());
            }
            offer(c, agent, &fit.dogma, at).await?;
            c.notify("OnAgentMissionChange", vec![Value::str("offered"), Value::Int(agent.id)]);
            let m = mission_with(c, agent.id).await?.ok_or_else(|| CallError::Internal(anyhow::anyhow!("offer vanished")))?;
            let (s, a) = view(c, &m, agent).await?;
            conversation(s, a, none())
        }
        (Some(ACT_REQUEST | ACT_VIEW), Some(m)) => {
            let (s, a) = view(c, &m, agent).await?;
            conversation(s, a, none())
        }
        (Some(choice), Some(m)) if choice >= ACT_OPTION && m.state == STATE_OFFERED && m.kind == Kind::Interaction => {
            finish(c, &m, agent, Some((choice - ACT_OPTION) as usize)).await?;
            let s = dialogue::says(&c.sde, &m, "messages.mission.completed.agentsays", messages::MISSION_ACCEPTED_CONFIRMATION).await?;
            conversation(s, actions(&[(ACT_REQUEST, BTN_REQUEST)]), last_action(true, false, false))
        }
        (Some(ACT_ACCEPT), Some(m)) if m.state == STATE_OFFERED => {
            let me = c.session.int("charid").unwrap_or(0);
            let db = c.db.clone();
            let sde = c.sde.clone();
            infinity_social::missions::acceptance::accept(&db, &sde, me, agent, &m,
                |value, outbox: crate::db::outbox::Outbox| std::future::ready(crate::db::outbox::dispatch_client(value, outbox, c))).await?;
            info!(target: "infinity_server::services::missions::agent_mgr", user = c.login.user_id, "agent {}: mission {} accepted", agent.id, m.mission_id);
            let s = dialogue::says(&c.sde, &m, "messages.mission.accepted.agentsays", messages::MISSION_ACCEPTED_DESTINATION_LOGGED).await?;
            conversation(s, actions(&[(ACT_QUIT, BTN_QUIT)]), none())
        }
        (Some(ACT_DECLINE), Some(m)) if m.state == STATE_OFFERED => {
            end_mission(c, &m, agent, false).await?;
            let s = dialogue::says(&c.sde, &m, "messages.mission.declined.agentsays", messages::MISSION_DECLINED).await?;
            conversation(s, Value::list([]), last_action(false, true, false))
        }
        (Some(ACT_COMPLETE), Some(m)) if ready(c, &m, agent).await? => {
            finish(c, &m, agent, None).await?;
            let s = dialogue::says(&c.sde, &m, "messages.mission.completed.agentsays", messages::MISSION_REWARD_DELIVERY).await?;
            let next = if m.arc_id.is_some() { actions(&[(ACT_REQUEST, BTN_REQUEST)]) } else { Value::list([]) };
            conversation(s, next, last_action(true, false, false))
        }
        (Some(ACT_QUIT), Some(m)) => {
            end_mission(c, &m, agent, true).await?;
            let s = dialogue::says(&c.sde, &m, "messages.mission.quitted.agentsays", messages::MISSION_QUIT).await?;
            conversation(s, Value::list([]), last_action(false, false, true))
        }
        (_, current) => match current {
            Some(m) => {
                let (s, a) = view(c, &m, agent).await?;
                conversation(s, a, none())
            }
            None => conversation(Value::unicode(messages::PILOT_GREETING), actions(&[(ACT_REQUEST, BTN_REQUEST)]), none()),
        },
    }
}

async fn journal(c: &Client, agent_id: Option<i64>) -> CallResult {
    let mut rows = Vec::new();
    for mission in missions_of(c, agent_id).await? {
        if let Some(agent) = agent(mission.agent_id).filter(|a| c.sde.agents_in_space.get(a.id).is_some() && c.sde.map.station(a.station_id).is_none()) {
            space_agents::ensure(c, agent).await?;
        }
        rows.push(dialogue::journal_row(&c.db, &c.sde, &mission, agent).await?);
    }
    Ok(Value::tuple([Value::List(rows), research::journal(c, agent_id).await?]))
}

fn has_keywords(call: &Call<'_>) -> bool {
    match call.kwargs { Value::None => false, Value::Dict(fields) => !fields.is_empty(), _ => true }
}

/// agents.IsAgentAvailable updates its cache, then indexes every requested ID.
fn completed_career_agents(c: &Client, call: &Call<'_>) -> CallResult {
    use infinity_service::call::notify_error;
    if c.session.int("charid").filter(|id| *id > 0).is_none() {
        return Err(notify_error(messages::missions::CHARACTER_REQUIRED));
    }
    if has_keywords(call) { return Err(notify_error(messages::missions::CAREER_AGENT_ARGUMENTS)); }
    let [Value::List(ids) | Value::Tuple(ids)] = call.args else {
        return Err(notify_error(messages::missions::CAREER_AGENT_ARGUMENTS));
    };
    let mut unique = std::collections::BTreeSet::new();
    for id in ids {
        let Value::Int(id) = id else { return Err(notify_error(messages::missions::CAREER_AGENT_ARGUMENTS)) };
        if *id <= 0 { return Err(notify_error(messages::missions::CAREER_AGENT_ARGUMENTS)); }
        unique.insert(*id);
    }
    Ok(Value::Dict(unique.into_iter().map(|id| (Value::Int(id), Value::Bool(false))).collect()))
}

/// WarpToLocation(locationType, locationNumber, warpRange, fleet, referringAgentID, formation)
async fn warp_to_location(c: &mut Client, agent: &Agent, call: &Call<'_>) -> CallResult {
    let kind = call.args.first().and_then(|v| v.as_text()).map(|s| s.into_owned()).unwrap_or_default();
    let range = call.args.get(2).and_then(|v| v.as_float()).unwrap_or(0.0);
    let order = if call.args.get(3).is_some_and(|v| matches!(v, Value::Bool(true)) || v.as_int().is_some_and(|i| i != 0)) {
        Some(super::super::fleets::warp::authorize(c, call.args.get(5)).await?)
    } else { None };
    let here = c.session.int("solarsystemid");
    match kind.as_str() {
        "dungeon" => {
            let Some(m) = mission_with(c, agent.id).await?.filter(|m| m.state == STATE_ACCEPTED && m.kind == Kind::Kill) else { return Ok(Value::None) };
            if here != Some(m.system_id) {
                return Ok(Value::None);
            }
            ensure_site(c, &m).await?;
            super::ship::warp_destination(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, here, order, crate::space::system::warp::WarpDestination::Ordinary { point: m.pos, object_radius: None, min_range: range }, None, Value::Dict(vec![])).await
        }
        "agenthomebase" => {
            if c.sde.map.station(agent.station_id).is_none() && c.sde.agents_in_space.get(agent.id).is_some() {
                return space_agents::warp(c, agent, range, order).await;
            }
            let (station, _, system, pos) = dialogue::homebase(&c.db, &c.sde, agent).await?;
            if here != Some(system) {
                return Ok(Value::None);
            }
            let radius = c.world.with(system, move |s| s.ball(station).map(|b| b.radius as f64)).await.flatten().unwrap_or(FALLBACK_STATION_RADIUS);
            super::ship::warp_destination(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, here, order, crate::space::system::warp::WarpDestination::Ordinary { point: pos, object_radius: Some(radius), min_range: range }, None, Value::dict([("celestialID", Value::Int(station))])).await
        }
        _ => Ok(Value::None),
    }
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.method == "GetMessagesForEpicArcMissions" {
        return Some(dialogue::epic_arc_messages(&c.sde).await);
    }
    if call.method == "GetCompletedCareerAgentIDs" && !call.bound {
        return Some(completed_career_agents(c, call));
    }
    // Agency sends zero arguments on the agent moniker, even without a mission.
    if call.method == "WarpToAgentInSpace" {
        return Some(async {
            if !call.bound || !call.args.is_empty() || has_keywords(call) {
                return Err(infinity_service::call::notify_error(messages::missions::SPACE_AGENT_BOUND));
            }
            let agent = call.bind_params.and_then(Value::as_int).and_then(agent)
                .ok_or_else(|| infinity_service::call::notify_error(messages::missions::AGENT_REQUIRED))?;
            space_agents::warp(c, agent, 0.0, None).await
        }.await);
    }
    // The bound agent: Moniker('agentMgr', agentID).
    let bound_agent = if call.bound { call.bind_params.and_then(|p| p.as_int()).and_then(agent) } else { None };
    if call.method == "DoAction" && c.research_cancel_confirmation.is_some_and(|(character, id)|
        c.session.int("charid") != Some(character) || bound_agent.is_none_or(|agent| agent.id != id)) {
        c.research_cancel_confirmation = None;
    }
    let Some(agent) = bound_agent else {
        return match call.method {
            "GetMyJournalDetails" => Some(journal(c, None).await),
            "GetMyEpicArcStatus" => Some(epic_arc_status(c).await),
            "GetSolarSystemOfAgent" => {
                let id = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
                Some(Ok(c.sde.agents_in_space.get(id).map(|a| Value::Int(a.solar_system_id))
                    .or_else(|| super::agent(id).map(|a| Value::Int(a.system_id))).unwrap_or(Value::None)))
            }
            // Mission IDs switched off server-side (agents.IsMissionDisabled): none.
            "GetDisabledMissions" => Some(Ok(Value::list([]))),
            // Show info on an NPC that isn't an agent (a corporation CEO, say): no agent
            // details, which the info window skips.
            "GetInfoServiceDetails" => Some(Ok(Value::None)),
            _ => None,
        };
    };
    if call.method == "GetAgentLocationWrap" {
        return Some(async {
            if c.sde.map.station(agent.station_id).is_none() && c.sde.agents_in_space.get(agent.id).is_some() {
                space_agents::ensure(c, agent).await?;
            }
            dialogue::agent_location(&c.db, &c.sde, Some(agent)).await
        }.await);
    }
    if call.method == "WarpToLocation" { return Some(warp_to_location(c, agent, call).await); }
    let me = c.session.int("charid").unwrap_or(0);
    if agent.type_id == research::AGENT_TYPE_RESEARCH {
        match call.method {
            "GetInfoServiceDetails" => return Some(research::info(c, agent).await),
            "GetMyJournalDetails" => return Some(journal(c, Some(agent.id)).await),
            _ => {},
        }
    }
    let current = if agent.type_id == research::AGENT_TYPE_RESEARCH { None } else {
        match mission_with(c, agent.id).await {
            Ok(m) => m,
            Err(e) => return Some(Err(e)),
        }
    };
    Some(match call.method {
        "DoAction" => {
            if agent.type_id == research::AGENT_TYPE_RESEARCH && (has_keywords(call)
                || call.args.len() > 1 || call.args.first().is_some_and(|value| !matches!(value, Value::None | Value::Int(_)))) {
                c.research_cancel_confirmation = None;
                return Some(Err(infinity_service::call::notify_error(messages::research::INVALID_ACTION)));
            }
            let action = call.args.first().and_then(|v| v.as_int());
            let result = do_action(c, agent, action).await;
            if action.is_none() && result.is_ok() {
                let char_id = c.session.int("charid").unwrap_or(0);
                if let Err(error) = c.db.transaction(|_, outbox: &mut crate::db::outbox::Outbox| Box::pin(async move {
                    outbox.event(crate::lua::events::GameEvent::AgentConversationStarted { char_id, agent_id: agent.id });
                    Ok::<_, CallError>(())
                }), |(), _| async { Ok(()) }).await { return Some(Err(error)); }
            }
            result
        }
        "GetMissionBriefingInfo" => Ok(current.as_ref().map(briefing_info).unwrap_or(Value::None)),
        "GetMissionObjectiveInfo" => match &current {
            Some(m) => objective_info(c, m).await,
            None => Ok(Value::None),
        },
        "GetMissionJournalInfo" => match &current {
            Some(m) => match objective_info(c, m).await {
                Ok(objectives) => Ok(Value::dict([
                    ("missionNameID", Value::Int(m.name_id)),
                    ("contentID", Value::Int(m.mission_id as i64)),
                    ("briefingTextID", Value::Int(m.briefing_id)),
                    ("missionImage", Value::unicode("")),
                    ("expirationTime", Value::None),
                    ("missionState", Value::Int(m.state as i64)),
                    ("objectives", objectives),
                ])),
                Err(e) => Err(e),
            },
            None => Ok(Value::None),
        },
        "GetMissionKeywords" => Ok(current.as_ref().map(keywords).unwrap_or(Value::Dict(vec![]))),
        "GetMyJournalDetails" => journal(c, Some(agent.id)).await,
        "GotoLocation" | "GetEntryPoint" | "GetReplayTimestamp" | "GetDungeonShipRestrictions" => Ok(Value::None),
        "IsCheatingWithAgent" | "ShouldAlwaysAllowReplay" => Ok(Value::Bool(false)),
        "RemoveOfferFromJournal" => {
            if current.as_ref().is_some_and(|m| m.state == STATE_OFFERED) {
                if let Err(e) = remove(c, agent.id).await {
                    return Some(Err(e));
                }
                c.notify("OnAgentMissionChange", vec![Value::str("offer_removed"), Value::Int(agent.id)]);
            }
            Ok(Value::None)
        }
        "GetInfoServiceDetails" => Ok(keyval([
            ("stationID", Value::Int(agent.station_id)),
            ("level", Value::Int(agent.level)),
            ("services", Value::list([])),
            ("incompatible", Value::None),
        ])),
        _ => {
            let _ = me;
            return None;
        }
    })
}

#[cfg(all(test, feature = "tests-content"))]
mod tests;
