//! Agent dialogue, mission objective and journal projections over stored rows and SDE.
//! Mirrors station agents, agentDialogueUtil and epic_arcs_data; live encounter facts are caller supplied.
//! Space-agent links read committed game.space_agent_locations prepared by the runtime;
//! unsupported space mission content is not inferred from those scene objects.
use super::{Agent, Mission, Kind, STATE_OFFERED, STATE_ACCEPTED, protocol::*, mechanics::{has_goods, message, options}};
use infinity_storage::Executor;
use infinity_service::{identity::Identity, call::{CallError, CallResult}, values::keyval};
use infinity_sde::Sde;
use infinity_core::{consts::{TYPE_SOLAR_SYSTEM, TYPE_CREDITS}, messages};
use marshal::Value;
pub fn keywords(m: &Mission) -> Value {
    Value::dict([("dungeonLocationID", Value::Int(m.system_id)), ("dungeonSolarSystemID", Value::Int(m.system_id))])
}

/// A location for agentDialogueUtil.LocationWrapper.
fn site_location(m: &Mission) -> Value {
    Value::dict([
        ("locationID", Value::Int(m.system_id)),
        ("locationType", Value::str("dungeon")),
        ("solarsystemID", Value::Int(m.system_id)),
        ("typeID", Value::Int(TYPE_SOLAR_SYSTEM as i64)),
        ("coords", Value::tuple(m.pos.map(Value::Float))),
        ("agentID", Value::Int(m.agent_id)),
    ])
}


/// The station or committed space entity used by every agenthomebase consumer.
pub async fn homebase(db: &(impl Executor + ?Sized), sde: &Sde, agent: &Agent) -> Result<(i64, i64, i64, infinity_core::vector::V3), CallError> {
    if let Some(r) = sde.map.station(agent.station_id) {
        return Ok((agent.station_id, r.type_id.expect("station type_id is NULL"), r.solar_system_id.expect("station solar_system_id is NULL"),
            [r.x.unwrap_or(0.0), r.y.unwrap_or(0.0), r.z.unwrap_or(0.0)]));
    }
    let projected = sde.agents_in_space.get(agent.id)
        .ok_or_else(|| infinity_service::call::notify_error(messages::missions::SPACE_AGENT_REQUIRED))?;
    let location = infinity_storage::dao::space_agents::get(db, agent.id).await?
        .filter(|row| row.solar_system_id == projected.solar_system_id && row.pos.iter().all(|n| n.is_finite()))
        .ok_or_else(|| infinity_service::call::notify_error(messages::missions::SPACE_AGENT_POSITION))?;
    Ok((location.item_id, i64::from(projected.type_id), location.solar_system_id, location.pos))
}

/// Where an agent sits, as a LocationWrapper dict.
pub async fn agent_location(db: &(impl Executor + ?Sized), sde: &Sde, agent: Option<&Agent>) -> Result<Value, CallError> {
    let Some(a) = agent else { return Ok(Value::None) };
    let (station, ty, system, pos) = homebase(db, sde, a).await?;
    if sde.map.station(a.station_id).is_none() {
        return Ok(Value::dict([
            ("locationID", Value::Int(system)),
            ("locationType", Value::str("agenthomebase")),
            ("solarsystemID", Value::Int(system)),
            ("typeID", Value::Int(i64::from(TYPE_SOLAR_SYSTEM))),
            ("coords", Value::tuple(pos.map(Value::Float))),
            ("agentID", Value::Int(a.id)),
            ("shipTypeID", Value::Int(ty)),
        ]));
    }
    Ok(Value::dict([
        ("locationID", Value::Int(station)),
        ("locationType", Value::str("station")),
        ("solarsystemID", Value::Int(system)),
        ("typeID", Value::Int(ty)),
    ]))
}

/// Encode objective details without changing the caller's objective or completion policy.
fn objective_value(
    m: &Mission, completion: i64, objectives: Value, dungeons: Value, system: i64,
) -> Value {
    Value::dict([
        ("importantStandings", Value::Int(0)),
        ("completionStatus", Value::Int(completion)),
        ("missionTitleID", Value::Int(m.name_id)),
        ("missionState", Value::Int(m.state as i64)),
        ("objectives", objectives),
        ("dungeons", dungeons),
        ("locations", Value::list([Value::Int(system)])),
        ("agentGift", Value::list([])),
        ("normalRewards", Value::list([Value::tuple([Value::Int(TYPE_CREDITS), Value::Int(m.reward_isk), Value::None])])),
        ("loyaltyPoints", Value::Int(m.reward_lp)),
        ("researchPoints", Value::Int(0)),
        ("bonusRewards", Value::list((m.bonus_isk > 0 && m.bonus_minutes > 0).then(|| Value::tuple([
            Value::Int(m.bonus_remaining(infinity_core::time::filetime_now())), Value::Int(TYPE_CREDITS),
            Value::Int(m.bonus_isk), Value::None, Value::Int(m.bonus_minutes),
        ])).into_iter())),
        ("collateral", Value::list([])),
        ("contentID", Value::Int(m.mission_id as i64)),
    ])
}

/// GetMissionObjectiveInfo: kill missions list their site, the others their hand-in
/// (agentDialogueUtil._ProcessObjectiveEntry: 'agent', 'transport', 'fetch').
pub async fn objective_info<'a>(db: &(impl Executor + ?Sized), sde: &Sde, identity: Identity, m: &Mission, agent: impl Fn(i64) -> Option<&'a Agent> + Sync) -> Result<Value, CallError> {
    let hand_in = m.hand_in_agent();
    let mut objectives = vec![];
    let cargo_value = |has: bool, (type_id, qty): (i32, i32), volume: f64| {
        Value::dict([("hasCargo", Value::Bool(has)), ("quantity", Value::Int(qty as i64)), ("typeID", Value::Int(type_id as i64)), ("volume", Value::Float(volume))])
    };
    let volume = |(type_id, qty): (i32, i32)| infinity_service::item_volume::item_volume(sde, type_id, false, i64::from(qty), None);
    match (m.kind, m.cargo) {
        (Kind::Talk, _) => objectives.push(Value::tuple([Value::str("agent"), Value::tuple([Value::Int(hand_in), agent_location(db, sde, agent(hand_in)).await?])])),
        (Kind::Courier, Some(cargo)) => {
            let station = agent(hand_in).map(|a| a.station_id).unwrap_or(0);
            let has = has_goods(db, sde, identity, station, cargo).await? || m.state == STATE_ACCEPTED;
            let data = Value::tuple([
                Value::Int(m.agent_id),
                agent_location(db, sde, agent(m.agent_id)).await?,
                Value::Int(hand_in),
                agent_location(db, sde, agent(hand_in)).await?,
                cargo_value(has, cargo, volume(cargo)?),
            ]);
            objectives.push(Value::tuple([Value::str("transport"), data]));
        }
        (Kind::Trade, Some(cargo)) => {
            let station = agent(hand_in).map(|a| a.station_id).unwrap_or(0);
            let has = has_goods(db, sde, identity, station, cargo).await?;
            let data = Value::tuple([Value::Int(hand_in), agent_location(db, sde, agent(hand_in)).await?, cargo_value(has, cargo, volume(cargo)?)]);
            objectives.push(Value::tuple([Value::str("fetch"), data]));
        }
        _ => {}
    }
    let system = sde.agents_in_space.get(hand_in).map(|a| a.solar_system_id)
        .or_else(|| agent(hand_in).map(|a| a.system_id)).unwrap_or(m.system_id);
    Ok(objective_value(
        m, 0, Value::List(objectives), Value::list([]), system,
    ))
}

pub fn kill_objective_info(m: &Mission, done: bool) -> Value {
    let mut dungeon = vec![
        ("dungeonID", Value::Int(m.dungeon_id as i64)),
        ("optional", Value::Bool(false)),
        ("objectiveCompleted", if done { Value::Int(1) } else { Value::None }),
        ("location", site_location(m)),
        ("ownerID", Value::Int(m.faction_id)),
    ];
    if done {
        dungeon.push(("completionStatus", Value::Int(1)));
    }
    objective_value(
        m, i64::from(done), Value::list([]), Value::list([Value::dict(dungeon)]), m.system_id,
    )
}

/// appConst.agentMissionBriefing* keys.
pub fn briefing_info(m: &Mission) -> Value {
    Value::dict([
        ("ContentID", Value::Int(m.mission_id as i64)),
        ("Decline Time", Value::None),
        ("Expiration Time", Value::None),
        ("Mission Title ID", Value::Int(m.name_id)),
        ("Mission Briefing ID", Value::Int(m.briefing_id)),
        ("Mission Keywords", keywords(m)),
        ("Mission Image", Value::unicode("")),
        ("AcceptTimestamp", m.accepted_at.map(Value::Int).unwrap_or(Value::None)),
    ])
}

/// A journal row: (missionState, important, missionTypeLabel, missionNameID, agentID,
/// expirationTime, bookmarks, remoteOfferable, remoteCompletable, contentID).
pub async fn journal_row<'a>(db: &(impl Executor + ?Sized), sde: &Sde, m: &Mission, agent: impl Fn(i64) -> Option<&'a Agent>) -> Result<Value, CallError> {
    let mut bookmarks = vec![];
    if let Some(agent) = agent(m.agent_id) {
        let (station, station_type, station_system, pos) = homebase(db, sde, agent).await?;
        bookmarks.push(keyval([
            ("agentID", Value::Int(m.agent_id)),
            ("locationType", Value::str("agenthomebase")),
            ("locationNumber", Value::Int(0)),
            ("hint", Value::str("UI/Agents/Bookmarks/AgentBase")),
            ("locationID", Value::Int(station_system)),
            ("itemID", Value::Int(station)),
            ("typeID", Value::Int(station_type)),
            ("x", Value::Float(pos[0])),
            ("y", Value::Float(pos[1])),
            ("z", Value::Float(pos[2])),
            ("solarsystemID", Value::Int(station_system)),
        ]));
    }
    if m.state == STATE_ACCEPTED && m.kind == Kind::Kill {
        bookmarks.push(keyval([
            ("agentID", Value::Int(m.agent_id)),
            ("locationType", Value::str("dungeon")),
            ("locationNumber", Value::Int(0)),
            ("hint", Value::str("UI/Agents/Bookmarks/Encounter/Deadspace")),
            ("locationID", Value::Int(m.system_id)),
            ("itemID", Value::Int(m.system_id)),
            ("typeID", Value::Int(TYPE_SOLAR_SYSTEM as i64)),
            ("x", Value::Float(m.pos[0])),
            ("y", Value::Float(m.pos[1])),
            ("z", Value::Float(m.pos[2])),
            ("solarsystemID", Value::Int(m.system_id)),
        ]));
    }
    Ok(Value::tuple([
        Value::Int(m.state as i64),
        Value::Bool(false),
        Value::str(m.kind.journal_label(m.arc_id.is_some())),
        Value::Int(m.name_id),
        Value::Int(m.agent_id),
        Value::None,
        Value::List(bookmarks),
        Value::Bool(false),
        Value::Bool(false),
        Value::Int(m.mission_id as i64),
    ]))
}


/// {messageType: {missionID: messageID}} for every epic arc journal message
/// (evemissions.common.epic_arcs_data MESSAGE_*). The epic arc controller asks once per
/// mission node; the projected data is shared and the wire value is built per call.
pub async fn epic_arc_messages(sde: &Sde) -> CallResult {
    let mut by_type: Vec<(String, Vec<(Value, Value)>)> = vec![];
    for r in sde.missions.journal() {
        let kind = r.key.clone();
        let entry = (Value::Int(i64::from(r.mission_id)), Value::Int(r.message_id.expect("epic arc journal message_id is NULL")));
        match by_type.last_mut() {
            Some((k, list)) if *k == kind => list.push(entry),
            _ => by_type.push((kind, vec![entry])),
        }
    }
    Ok(Value::Dict(by_type.into_iter().map(|(k, list)| (Value::str(k), Value::Dict(list))).collect()))
}

/// A mission message `(messageID, contentID)`, or `fallback` text when the mission has none.
pub async fn says(sde: &Sde, m: &Mission, key: &str, fallback: &str) -> Result<Value, CallError> {
    Ok(match message(sde, m.mission_id, key).await? {
        Some(id) => Value::tuple([Value::Int(id), Value::Int(m.mission_id as i64)]),
        None => Value::unicode(fallback),
    })
}

pub fn actions(list: &[(i64, i64)]) -> Value {
    Value::list(list.iter().map(|(id, button)| Value::tuple([Value::Int(*id), Value::Int(*button)])))
}

pub fn last_action(completed: bool, declined: bool, quit: bool) -> Value {
    Value::dict([
        ("missionCompleted", Value::Bool(completed)),
        ("missionDeclined", Value::Bool(declined)),
        ("missionQuit", Value::Bool(quit)),
        ("missionCantReplay", Value::None),
        ("loyaltyPoints", Value::Int(0)),
    ])
}

/// An agent interaction's answers as special-interaction actions: each shows its
/// message as a link (agentDialogueWindow.GetSpecialInteractionHTML).
async fn option_actions(sde: &Sde, m: &Mission) -> Result<Vec<Value>, CallError> {
    Ok(options(sde, m.mission_id)
        .await?
        .into_iter()
        .enumerate()
        .map(|(i, msg)| {
            let briefing = Value::dict([
                ("ContentID", Value::Int(m.mission_id as i64)),
                ("Mission Title ID", Value::Int(msg)),
                ("Mission Briefing ID", Value::None),
                ("Mission Keywords", keywords(m)),
            ]);
            Value::tuple([Value::Int(ACT_OPTION + i as i64), briefing])
        })
        .collect())
}

/// What the agent says about a mission it has with us, and what we can do about it.
pub async fn view(sde: &Sde, m: &Mission, ready: bool) -> Result<(Value, Value), CallError> {
    Ok(if m.state == STATE_OFFERED && m.kind == Kind::Interaction {
        let mut acts = option_actions(sde, m).await?;
        acts.push(Value::tuple([Value::Int(ACT_DECLINE), Value::Int(BTN_DECLINE)]));
        (Value::tuple([Value::Int(m.briefing_id), Value::Int(m.mission_id as i64)]), Value::List(acts))
    } else if m.state == STATE_OFFERED {
        (
            Value::tuple([Value::Int(m.briefing_id), Value::Int(m.mission_id as i64)]),
            actions(&[(ACT_ACCEPT, BTN_ACCEPT), (ACT_DECLINE, BTN_DECLINE)]),
        )
    } else if ready {
        let done = if m.kind == Kind::Kill { messages::MISSION_TARGET_CLEARED_COMPLETE } else { messages::MISSION_READY_COMPLETE };
        (Value::unicode(done), actions(&[(ACT_COMPLETE, BTN_COMPLETE), (ACT_QUIT, BTN_QUIT)]))
    } else if m.kind != Kind::Kill {
        let hint = match m.kind {
            Kind::Talk | Kind::Courier if m.dest_agent.is_some() => messages::MISSION_FIND_AGENT_DELIVER,
            Kind::Courier | Kind::Trade => messages::MISSION_DELIVER_TO_STATION_HANGAR,
            _ => messages::MISSION_INCOMPLETE,
        };
        (says(sde, m, "messages.root.missioninprogress.agentsays", hint).await?, actions(&[(ACT_QUIT, BTN_QUIT)]))
    } else {
        (
            says(sde, m, "messages.root.missioninprogress.agentsays", messages::MISSION_TARGET_REMAINS).await?,
            actions(&[(ACT_QUIT, BTN_QUIT)]),
        )
    })
}

pub fn conversation(says: Value, acts: Value, last: Value) -> CallResult {
    // ((agentSays, actions), lastActionInfo)
    Ok(Value::tuple([Value::tuple([says, acts]), last]))
}
