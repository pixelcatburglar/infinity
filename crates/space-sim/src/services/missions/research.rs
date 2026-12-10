//! Research-agent dialogue and info/journal projections for agentMgr.
//! Mirrors agentDialogueWindow, agents and browserResearch: seven-field journal
//! tuples, a research KeyVal service, and explicit field/quantity links. Business
//! settlement reads game.research_agents lazily; there is no research timer or
//! ordinary mission offer. Cancellation confirmation belongs to this connection.
use super::*;
use infinity_core::{messages::research as text, time::filetime_now};
use infinity_service::{call::notify_error, identity::Identity};
use infinity_social::missions::{dialogue::{actions, conversation, last_action}, research as business};

/// appConst.agentTypeResearchAgent.
pub(super) const AGENT_TYPE_RESEARCH: i64 = 4;
/// appConst.BTN_START_RESEARCH, BTN_CANCEL_RESEARCH, BTN_BUY_DATACORES, BTN_YES, BTN_NO.
const BTN_START: i64 = 12;
const BTN_CANCEL: i64 = 13;
const BTN_BUY: i64 = 14;
const BTN_YES: i64 = 18;
const BTN_NO: i64 = 19;
/// Server-authored action tokens, isolated from ordinary mission actions.
const ACT_START: i64 = 100;
const ACT_CANCEL: i64 = 101;
const ACT_BUY: i64 = 102;
const ACT_YES: i64 = 103;
const ACT_NO: i64 = 104;
const ACT_BUY_ONE: i64 = 105;
const ACT_BUY_ALL: i64 = 106;
/// Stable sorted SDE field index added to this server-authored action token.
const ACT_FIELD: i64 = 1000;

fn character(c: &Client) -> Result<i64, CallError> {
    let me = Identity::from_session(&c.session).char_id;
    if me <= 0 { return Err(notify_error(text::INVALID_ACTION)); }
    Ok(me)
}
fn reply(text: impl AsRef<str>, options: Value) -> CallResult {
    conversation(Value::unicode(text.as_ref()), options, last_action(false, false, false))
}
fn links(options: impl IntoIterator<Item = (i64, String)>) -> Value {
    Value::list(options.into_iter().map(|(id, label)| Value::tuple([Value::Int(id), Value::unicode(label)])))
}
fn field_name(c: &Client, skill: i32) -> &str {
    c.sde.types.get(skill).and_then(|ty| ty.name.as_deref()).unwrap_or_default()
}

pub(super) async fn journal(c: &Client, bound: Option<i64>) -> CallResult {
    let me = Identity::from_session(&c.session).char_id;
    if me <= 0 { return Ok(Value::list([])); }
    let mut agents: Vec<_> = super::agents().values().filter(|a| a.type_id == AGENT_TYPE_RESEARCH && bound.is_none_or(|id| id == a.id)).copied().collect();
    agents.sort_unstable_by_key(|a| a.id);
    let projects = business::list(&c.db, &c.sde, me, &agents, filetime_now).await?;
    Ok(Value::list(projects.into_iter().filter_map(|p| {
        let a = super::agent(p.agent_id)?;
        Some(Value::tuple([
            Value::Int(p.agent_id), Value::Int(i64::from(p.skill_type_id)),
            Value::Float(p.points_per_day), Value::Float(p.points),
            Value::Int(a.level), Value::Int(0), Value::Int(a.station_id),
        ]))
    })))
}

pub(super) async fn info(c: &Client, agent: &Agent) -> CallResult {
    let me = Identity::from_session(&c.session).char_id;
    let project = if me > 0 { business::view(&c.db, &c.sde, me, agent, filetime_now).await? } else { None };
    let skills = Value::list(c.sde.missions.research.skills(agent.id).iter().map(|&skill| {
        Value::tuple([Value::Int(i64::from(skill)), keyval([("effectiveSkillLevel", Value::Int(agent.level))])])
    }));
    let data = project.map(|p| Value::dict([
        ("skillTypeID", Value::Int(i64::from(p.skill_type_id))),
        ("points", Value::Float(p.points)), ("pointsPerDay", Value::Float(p.points_per_day)),
    ])).unwrap_or(Value::None);
    Ok(keyval([
        ("stationID", Value::Int(agent.station_id)), ("level", Value::Int(agent.level)),
        ("services", Value::list([keyval([
            ("agentServiceType", Value::str("research")), ("skills", skills), ("researchData", data),
        ])])), ("incompatible", Value::None),
    ]))
}

async fn idle(c: &Client, agent: &Agent, me: i64) -> CallResult {
    if let Some(p) = business::view(&c.db, &c.sde, me, agent, filetime_now).await? {
        return reply(text::current(field_name(c, p.skill_type_id), p.points, p.points_per_day, business::affordable(p.points)),
            actions(&[(ACT_BUY, BTN_BUY), (ACT_CANCEL, BTN_CANCEL)]));
    }
    let fit = crate::services::fit::Fit::load_character_at(&c.db, c.sde.clone(), me, filetime_now()).await?;
    if let Some(reason) = business::access_refusal(&c.db, &fit.dogma, me, agent).await? {
        return reply(reason, Value::list([]));
    }
    reply(text::GREETING, actions(&[(ACT_START, BTN_START)]))
}

pub(super) async fn do_action(c: &mut Client, agent: &Agent, action: Option<i64>) -> CallResult {
    let me = character(c)?;
    let confirmed = c.research_cancel_confirmation.take() == Some((me, agent.id));
    match action {
        None | Some(ACT_NO) => idle(c, agent, me).await,
        Some(ACT_START) => {
            let fields = business::fields(&c.db, &c.sde, me, agent, filetime_now).await?;
            reply(text::GREETING, links(fields.iter().enumerate().map(|(index, field)| {
                (ACT_FIELD + index as i64, text::select_field(field_name(c, field.skill_type_id), agent.level, field.points_per_day))
            })))
        }
        Some(id) if id >= ACT_FIELD => {
            let skill = c.sde.missions.research.skills(agent.id).get((id - ACT_FIELD) as usize).copied()
                .ok_or_else(|| notify_error(text::INVALID_ACTION))?;
            let db = c.db.clone(); let sde = c.sde.clone();
            business::start(&db, &sde, me, agent, skill, filetime_now,
                |value, outbox: crate::db::outbox::Outbox| std::future::ready(crate::db::outbox::dispatch_client(value, outbox, c))).await?;
            idle(c, agent, me).await
        }
        Some(ACT_BUY) => {
            let project = business::view(&c.db, &c.sde, me, agent, filetime_now).await?.ok_or_else(|| notify_error(text::NO_PROJECT))?;
            let count = business::affordable(project.points);
            if count < 1 { return reply(text::INSUFFICIENT_RP, actions(&[(ACT_CANCEL, BTN_CANCEL)])); }
            reply(text::current(field_name(c, project.skill_type_id), project.points, project.points_per_day, count),
                links([(ACT_BUY_ONE, text::BUY_ONE.to_owned()), (ACT_BUY_ALL, text::buy_all(count))]))
        }
        Some(ACT_BUY_ONE | ACT_BUY_ALL) => {
            let count = if action == Some(ACT_BUY_ONE) { 1 } else {
                let project = business::view(&c.db, &c.sde, me, agent, filetime_now).await?.ok_or_else(|| notify_error(text::NO_PROJECT))?;
                business::affordable(project.points)
            };
            if count < 1 { return Err(notify_error(text::INSUFFICIENT_RP)); }
            let db = c.db.clone(); let sde = c.sde.clone();
            let points = business::buy(&db, &sde, me, agent, count, filetime_now,
                |value, outbox: crate::db::outbox::Outbox| std::future::ready(crate::db::outbox::dispatch_client(value, outbox, c))).await?;
            reply(text::bought(count, points), actions(&[(ACT_BUY, BTN_BUY), (ACT_CANCEL, BTN_CANCEL)]))
        }
        Some(ACT_CANCEL) => {
            if business::view(&c.db, &c.sde, me, agent, filetime_now).await?.is_none() { return Err(notify_error(text::NO_PROJECT)); }
            c.research_cancel_confirmation = Some((me, agent.id));
            reply(text::CANCEL_CONFIRM, actions(&[(ACT_YES, BTN_YES), (ACT_NO, BTN_NO)]))
        }
        Some(ACT_YES) if confirmed => {
            let db = c.db.clone();
            business::cancel(&db, me, agent,
                |value, outbox: crate::db::outbox::Outbox| std::future::ready(crate::db::outbox::dispatch_client(value, outbox, c))).await?;
            reply(text::CANCELLED, actions(&[(ACT_START, BTN_START)]))
        }
        _ => Err(notify_error(text::INVALID_ACTION)),
    }
}

#[cfg(all(test, feature = "tests-social"))]
mod tests;
