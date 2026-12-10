//! Typed request decoding, retaining protobuf oneof and exact scalar presence.
//! Uses the goal messenger's original field names; no wallet or access checks.
use anyhow::{Context, Result, ensure};
use prost::Message;
use prost_reflect::{DynamicMessage, Value};
use super::model::{GoalId, Page, Request};
use crate::lua::content::corporation_projects::{self as content, Definitions, model::*};
use crate::gateway::message::{msg_field, str_field, TIMESTAMP_MIN, TIMESTAMP_MAX};
fn required(message: &DynamicMessage, name: &str) -> Result<DynamicMessage> {
    ensure!(message.has_field_by_name(name), "missing {name}");
    msg_field(message, name).with_context(|| format!("invalid {name}"))
}
fn u64_field(m: &DynamicMessage, name: &str) -> Result<u64> { m.get_field_by_name(name).and_then(|v| v.as_u64()).with_context(|| format!("invalid {name}")) }
fn i64_field(m: &DynamicMessage, name: &str) -> Result<i64> { m.get_field_by_name(name).and_then(|v| v.as_i64()).with_context(|| format!("invalid {name}")) }
fn i32_field(m: &DynamicMessage, name: &str) -> Result<i32> { m.get_field_by_name(name).and_then(|v| v.as_i32()).with_context(|| format!("invalid {name}")) }
fn bool_field(m: &DynamicMessage, name: &str) -> Result<bool> { m.get_field_by_name(name).and_then(|v| v.as_bool()).with_context(|| format!("invalid {name}")) }
fn list(m: &DynamicMessage, name: &str) -> Result<Vec<DynamicMessage>> {
    let value = m.get_field_by_name(name).with_context(|| format!("missing {name}"))?;
    let Value::List(values) = value.as_ref() else { anyhow::bail!("invalid list") };
    values.iter().map(|v| v.as_message().cloned().context("invalid list element")).collect()
}
fn goal(message: &DynamicMessage, field: &str) -> Result<GoalId> {
    let id = required(message, field)?;
    let value = id.get_field_by_name("uuid").context("missing goal UUID")?;
    value.as_bytes().context("invalid goal UUID")?.as_ref().try_into().context("invalid goal UUID length")
}
fn page(message: &DynamicMessage) -> Result<Page> {
    let Some(page) = msg_field(message, "page") else { return Ok(Page { size: 0, token: String::new() }); };
    Ok(Page { size: page.get_field_by_name("size").and_then(|v| v.as_u32()).context("invalid page size")?, token: str_field(&page, "token") })
}
fn timestamp(m: &DynamicMessage) -> Result<Timestamp> {
    let result = Timestamp { seconds: i64_field(m, "seconds")?, nanos: i32_field(m, "nanos")? };
    ensure!((TIMESTAMP_MIN..=TIMESTAMP_MAX).contains(&result.seconds) && (0..NANOS_PER_UNIT as i32).contains(&result.nanos), "invalid timestamp");
    Ok(result)
}
fn limit(m: &DynamicMessage, unlimited: &str, limited: &str) -> Result<Option<Limit>> {
    if m.has_field_by_name(unlimited) { Ok(Some(Limit::Unlimited(bool_field(m, unlimited)?))) }
    else if m.has_field_by_name(limited) { Ok(Some(Limit::Limited(u64_field(m, limited)?))) } else { Ok(None) }
}
fn draft(m: &DynamicMessage, definitions: &Definitions) -> Result<Draft> {
    let configuration = content::decode_configuration(&required(m, "contribution_configuration")?, definitions)?;
    let expiry = if m.has_field_by_name("no_expiry") { Some(Expiry::NoExpiry(bool_field(m, "no_expiry")?)) }
        else if m.has_field_by_name("timestamp") { Some(Expiry::At(timestamp(&required(m, "timestamp")?)?)) } else { None };
    let multiplier = if m.has_field_by_name("default") { Some(Multiplier::Default(bool_field(m, "default")?)) }
        else if m.has_field_by_name("scalar") { Some(Multiplier::Scalar(ExactScalar::from_wire(m.get_field_by_name("scalar").and_then(|v| v.as_f64()).context("invalid scalar")?)?)) } else { None };
    let mut reward_pools = Vec::new();
    for pool in list(m, "reward_pools")? {
        let amount = if let Some(isk) = msg_field(&pool, "isk") {
            let amount = required(&isk, "amount")?;
            let amount = Currency { units: i64_field(&amount, "units")?, nanos: i32_field(&amount, "nanos")? };
            amount.validate()?; Some(amount)
        } else { None };
        reward_pools.push(RewardPool { period: pool.get_field_by_name("period").and_then(|v| v.as_enum_number()).context("invalid reward period")?, amount });
    }
    let rewards = list(m, "rewards")?.into_iter().map(|m| Ok(LegacyReward { period: m.get_field_by_name("period").and_then(|v| v.as_enum_number()).context("invalid reward period")?, wire: m.encode_to_vec() })).collect::<Result<_>>()?;
    Ok(Draft { name: str_field(m, "name"), description: str_field(m, "description"), desired_progress: u64_field(m, "desired_progress")?, configuration, expiry,
        participation: limit(m, "unlimited", "limit")?, coverage: limit(m, "contribution_unlimited", "contribution_limit")?, multiplier,
        career: m.get_field_by_name("career").and_then(|v| v.as_enum_number()).context("invalid career")?, initial_progress: u64_field(m, "initial_progress")?, rewards, reward_pools })
}
pub(super) fn decode(name: &str, m: &DynamicMessage, definitions: &Definitions) -> Result<Request> {
    Ok(match name {
        "eve_public.goal.api.GetRequest" => Request::Get(goal(m, "goal")?),
        "eve_public.goal.api.GetCapacityRequest" => Request::Capacity,
        "eve_public.goal.api.CreateRequest" => Request::Create(draft(m, definitions)?),
        "eve_public.goal.api.CloseRequest" => Request::Close(goal(m, "goal")?),
        "eve_public.goal.api.DeleteRequest" => Request::Delete(goal(m, "goal")?),
        "eve_public.goal.api.SetCurrentProgressRequest" => Request::Manual { goal: goal(m, "goal")?, current: u64_field(m, "current_progress")?, new: u64_field(m, "new_progress")? },
        "eve_public.corporationgoal.api.GetActiveRequest" => Request::Active(page(m)?),
        "eve_public.corporationgoal.api.GetMineWithRewardsRequest" => Request::Mine(page(m)?),
        "eve_public.corporationgoal.api.GetInactiveRequest" => {
            let span = required(m, "ended_timespan")?;
            let start = timestamp(&required(&span, "start_time")?)?;
            let duration = required(&span, "duration")?;
            let duration = Duration { seconds: i64_field(&duration, "seconds")?, nanos: i32_field(&duration, "nanos")? };
            ensure!(duration.seconds >= 0 && (0..NANOS_PER_UNIT as i32).contains(&duration.nanos), "invalid ended timespan");
            Request::Inactive { page: page(m)?, start, duration }
        }
        "eve_public.corporationgoal.api.GetMyContributorSummaryForGoalRequest" => Request::MySummary(goal(m, "goal")?),
        "eve_public.corporationgoal.api.GetContributorSummariesForGoalRequest" => Request::Contributors { goal: goal(m, "goal")?, page: page(m)? },
        "eve_public.corporationgoal.api.RedeemMyRewardsRequest" => Request::Redeem(goal(m, "goal_id")?),
        _ => anyhow::bail!("unsupported corporation project request"),
    })
}
