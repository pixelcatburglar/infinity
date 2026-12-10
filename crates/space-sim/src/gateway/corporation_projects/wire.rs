//! Exact descriptor-backed project responses and eight committed notices.
//! Mirrors the goal messenger's read fields; all input DTOs are service-authorized.
//! No fallback values, recipient decisions or payment arithmetic are implemented here.
use anyhow::{Result, ensure};
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use super::model::*;
use crate::gateway::message::{self, child, named, nested, sequential, set};
use crate::lua::content::corporation_projects::model::{Currency, Expiry, Limit, Multiplier, Timestamp};
fn uuid(m: &mut DynamicMessage, field: &str, id: &GoalId) -> Result<()> {
    let mut value = child(&m.descriptor(), field)?;
    set(&mut value, "uuid", Value::Bytes(id.to_vec().into()))?; nested(m, field, value)
}
fn time(m: &mut DynamicMessage, field: &str, at: Timestamp) -> Result<()> {
    let mut value = child(&m.descriptor(), field)?;
    set(&mut value, "seconds", Value::I64(at.seconds))?; set(&mut value, "nanos", Value::I32(at.nanos))?;
    nested(m, field, value)
}
fn organization(m: &mut DynamicMessage, field: &str, corporation: i64) -> Result<()> {
    let mut value = child(&m.descriptor(), field)?;
    sequential(&mut value, "corporation", u64::try_from(corporation)?)?; nested(m, field, value)
}
fn currency(m: &mut DynamicMessage, field: &str, amount: Currency) -> Result<()> {
    amount.validate()?;
    let mut value = child(&m.descriptor(), field)?;
    let mut split = child(&value.descriptor(), "amount")?;
    set(&mut split, "units", Value::I64(amount.units))?; set(&mut split, "nanos", Value::I32(amount.nanos))?;
    nested(&mut value, "amount", split)?; nested(m, field, value)
}
fn limit(m: &mut DynamicMessage, unlimited: &str, limited: &str, value: &Option<Limit>) -> Result<()> {
    match value { Some(Limit::Unlimited(value)) => set(m, unlimited, Value::Bool(*value)), Some(Limit::Limited(value)) => set(m, limited, Value::U64(*value)), None => Ok(()) }
}
pub(super) fn goal(goal: &GoalSnapshot) -> Result<DynamicMessage> {
    let mut m = named("eve_public.goal.Attributes")?;
    time(&mut m, "created", goal.created)?;
    sequential(&mut m, "creator", u64::try_from(goal.creator)?)?;
    let mut progress = child(&m.descriptor(), "progress")?;
    set(&mut progress, "desired", Value::U64(goal.draft.desired_progress))?; set(&mut progress, "current", Value::U64(goal.current))?;
    nested(&mut m, "progress", progress)?;
    set(&mut m, "state", Value::EnumNumber(goal.state))?;
    let config = DynamicMessage::decode(message::message("eve_public.goal.ContributionConfiguration").ok_or_else(|| anyhow::anyhow!("missing contribution descriptor"))?, goal.draft.configuration.wire.as_slice())?;
    nested(&mut m, "contribution_config", config)?;
    set(&mut m, "user_input_name", Value::String(goal.draft.name.clone()))?;
    set(&mut m, "user_input_description", Value::String(goal.draft.description.clone()))?;
    set(&mut m, "career", Value::EnumNumber(goal.draft.career))?;
    organization(&mut m, "organization", goal.corporation)?;
    organization(&mut m, "assigner", goal.corporation)?; organization(&mut m, "assignee", goal.corporation)?;
    if let Some(finished) = goal.finished { time(&mut m, "finished", finished)?; } else { set(&mut m, "not_finished", Value::Bool(true))?; }
    match goal.draft.expiry {
        Some(Expiry::At(at)) => time(&mut m, "due", at)?,
        Some(Expiry::NoExpiry(value)) => set(&mut m, "no_due_timestamp", Value::Bool(value))?, None => (),
    }
    limit(&mut m, "unlimited", "limit", &goal.draft.participation)?;
    limit(&mut m, "contribution_unlimited", "contribution_limit", &goal.draft.coverage)?;
    match &goal.draft.multiplier {
        Some(Multiplier::Default(value)) => set(&mut m, "default", Value::Bool(*value))?,
        Some(Multiplier::Scalar(value)) => set(&mut m, "scalar", Value::F64(f64::from_bits(value.bits)))?, None => (),
    }
    let payments = goal.payments.iter().map(|payment| {
        let mut m = child(&m.descriptor(), "payment")?;
        uuid(&mut m, "asset", &payment.asset)?;
        set(&mut m, "period", Value::EnumNumber(payment.period))?;
        set(&mut m, "unspecified", Value::Bool(true))?;
        organization(&mut m, "benefactor", payment.benefactor)?;
        let mut capacity = child(&m.descriptor(), "capacity")?;
        set(&mut capacity, "original", Value::U64(payment.original))?; set(&mut capacity, "remaining", Value::U64(payment.remaining))?;
        nested(&mut m, "capacity", capacity)?; currency(&mut m, "unit", payment.unit)?;
        Ok(Value::Message(m))
    }).collect::<Result<Vec<_>>>()?;
    set(&mut m, "payment", Value::List(payments))?;
    let annotations = goal.annotations.iter().map(|(key, value)| {
        let mut annotation = child(&m.descriptor(), "ui_annotations")?;
        set(&mut annotation, "key", Value::String(key.clone()))?; set(&mut annotation, "value", Value::String(value.clone()))?;
        Ok(Value::Message(annotation))
    }).collect::<Result<Vec<_>>>()?;
    set(&mut m, "ui_annotations", Value::List(annotations))?;
    Ok(m)
}
fn summary(value: &ContributorSummary) -> Result<DynamicMessage> {
    let mut m = named("eve_public.goal.ContributorSummary")?;
    sequential(&mut m, "contributor", u64::try_from(value.contributor)?)?;
    uuid(&mut m, "goal", &value.goal)?; set(&mut m, "progress", Value::U64(value.progress))?;
    let earnings = value.earnings.iter().map(|earning| {
        let mut e = child(&m.descriptor(), "earnings")?;
        let mut quantity = child(&e.descriptor(), "quantity")?;
        set(&mut quantity, "total", Value::U64(earning.total))?; set(&mut quantity, "redeemed", Value::U64(earning.redeemed))?;
        nested(&mut e, "quantity", quantity)?; Ok(Value::Message(e))
    }).collect::<Result<Vec<_>>>()?;
    set(&mut m, "earnings", Value::List(earnings))?; Ok(m)
}
fn next_page(m: &mut DynamicMessage, next: &str) -> Result<()> {
    let mut page = child(&m.descriptor(), "next_page")?;
    set(&mut page, "token", Value::String(next.to_owned()))?; nested(m, "next_page", page)
}
pub(super) fn response(name: &str, value: Response) -> Result<DynamicMessage> {
    let mut m = message::response_for(name)?;
    match value {
        Response::Goal(value) => nested(&mut m, "goal", goal(&value)?)?,
        Response::Created(id) => uuid(&mut m, "goal", &id)?,
        Response::Capacity { count, capacity } => { set(&mut m, "count", Value::U32(count))?; set(&mut m, "capacity", Value::U32(capacity))?; }
        Response::Page { ids, next } => {
            let field = if name == "eve_public.corporationgoal.api.GetMineWithRewardsRequest" { "identifiers" } else { "goal_ids" };
            let values = ids.iter().map(|id| { let mut value = child(&m.descriptor(), field)?; set(&mut value, "uuid", Value::Bytes(id.to_vec().into()))?; Ok(Value::Message(value)) }).collect::<Result<Vec<_>>>()?;
            set(&mut m, field, Value::List(values))?; next_page(&mut m, &next)?;
        }
        Response::Summary(value) => nested(&mut m, "summary", summary(&value)?)?,
        Response::Contributors { summaries, next } => { set(&mut m, "summaries", Value::List(summaries.iter().map(summary).map(|r| r.map(Value::Message)).collect::<Result<_>>()?))?; next_page(&mut m, &next)?; }
        Response::Empty => ensure!(m.descriptor().fields().next().is_none(), "unexpected empty project response"),
    }
    Ok(m)
}
pub(super) fn notice(value: &Notice) -> Result<DynamicMessage> {
    let (name, id) = match value {
        Notice::Created { goal } => ("eve_public.goal.api.CreatedNotice", &goal.id),
        Notice::Deleted { goal } => ("eve_public.goal.api.DeletedNotice", goal),
        Notice::Closed { goal, .. } => ("eve_public.goal.api.ClosedNotice", goal),
        Notice::Completed { goal } => ("eve_public.goal.api.CompletedNotice", goal),
        Notice::Progressed { goal, .. } => ("eve_public.goal.api.ProgressedNotice", goal),
        Notice::Expired { goal } => ("eve_public.corporationgoal.api.ExpiredNotice", goal),
        Notice::Redeemed { goal, .. } => ("eve_public.corporationgoal.api.RedeemedNotice", goal),
        Notice::Contributed { goal, .. } => ("eve_public.goal.contribution.api.ContributedNotice", goal),
    };
    let mut m = named(name)?;
    if let Notice::Created { goal: value } = value { uuid(&mut m, "id", id)?; nested(&mut m, "goal", goal(value)?)?; }
    else { uuid(&mut m, "goal", id)?; }
    match value {
        Notice::Closed { closer, .. } => sequential(&mut m, "closer", u64::try_from(*closer)?)?,
        Notice::Progressed { current_progress, .. } => set(&mut m, "current_progress", Value::U64(*current_progress))?,
        Notice::Redeemed { quantity, .. } => set(&mut m, "quantity", Value::U64(*quantity))?,
        Notice::Contributed { timestamp, contributor, previous_progress, current_progress, .. } => {
            time(&mut m, "timestamp", *timestamp)?; sequential(&mut m, "contributor", u64::try_from(*contributor)?)?;
            set(&mut m, "previous_progress", Value::U64(*previous_progress))?; set(&mut m, "current_progress", Value::U64(*current_progress))?;
        }
        _ => (),
    }
    Ok(m)
}
