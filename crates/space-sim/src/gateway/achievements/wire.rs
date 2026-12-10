//! Descriptor-backed achievement state and six subscribed notice encoders.
//! Mirrors the achievement state models and AchievementNoticeListener. Service
//! results are authoritative; notices contain full state, never progress deltas.
use anyhow::{Context, Result};
use prost_reflect::{DynamicMessage, ReflectMessage, Value as PV};
use infinity_wire::protocol::target_group::Target;
use crate::services::achievements::{Uuid, Checklist, Progress, AchievementState, CategoryState, RewardSource, UnclaimedReward};
use super::super::{message::{child, msg_field, named, set, timestamp}, notices::GatewayNotice};

pub(super) fn uuid(request: &DynamicMessage, field: &str) -> Option<Uuid> {
    let id = msg_field(request, field)?;
    id.get_field_by_name("uuid")?.as_bytes()?.as_ref().try_into().ok()
}
pub(super) fn put_uuid(parent: &mut DynamicMessage, field: &str, id: &Uuid) -> Result<()> {
    let mut value = child(&parent.descriptor(), field)?;
    set(&mut value, "uuid", PV::Bytes(bytes::Bytes::copy_from_slice(id)))?;
    set(parent, field, PV::Message(value))
}
fn checklist(parent: &mut DynamicMessage, field: &str, items: &Checklist) -> Result<()> {
    let mut value = child(&parent.descriptor(), field)?;
    let mut entries = Vec::with_capacity(items.len());
    for (kind, values) in items {
        let mut entry = child(&value.descriptor(), "values")?;
        set(&mut entry, "value_type", PV::String(kind.clone()))?;
        set(&mut entry, "values", PV::List(values.iter().cloned().map(PV::String).collect()))?;
        entries.push(PV::Message(entry));
    }
    set(&mut value, "values", PV::List(entries))?;
    set(parent, field, PV::Message(value))
}
pub(super) fn read_checklist(value: &DynamicMessage) -> Result<Checklist> {
    let entries = value.get_field_by_name("values").context("missing checklist entries")?;
    let mut result = Checklist::new();
    for entry in entries.as_list().context("invalid checklist entries")? {
        let entry = entry.as_message().context("invalid checklist entry")?;
        let kind = super::super::message::str_field(entry, "value_type");
        anyhow::ensure!(!kind.is_empty(), "empty checklist value type");
        let values = entry.get_field_by_name("values").context("missing checklist values")?;
        let group = result.entry(kind).or_default();
        for value in values.as_list().context("invalid checklist values")? {
            group.insert(value.as_str().context("invalid checklist member")?.to_owned());
        }
    }
    Ok(result)
}
fn progress(parent: &mut DynamicMessage, value_field: &str, items_field: &str, state: &Progress) -> Result<()> {
    match state {
        Progress::Cumulative(value) => set(parent, value_field, PV::U64(*value)),
        Progress::Checklist(items) => checklist(parent, items_field, items),
    }
}
pub(super) fn achievement_state(response: &mut DynamicMessage, state: &AchievementState) -> Result<()> {
    if let Some(at) = state.completed_at { timestamp(response, "completed_date", at)?; }
    else { set(response, "not_completed", PV::Bool(true))?; }
    progress(response, "progress_value", "checklist", &state.progress)?;
    let mut milestones = Vec::with_capacity(state.reached_milestones.len());
    for milestone in &state.reached_milestones {
        let mut value = child(&response.descriptor(), "reached_milestones")?;
        put_uuid(&mut value, "milestone", &milestone.milestone)?;
        timestamp(&mut value, "reached_date", milestone.reached_at)?;
        set(&mut value, "category_points_awarded", PV::U32(milestone.category_points_awarded))?;
        milestones.push(PV::Message(value));
    }
    set(response, "reached_milestones", PV::List(milestones))
}
pub(super) fn category_state(response: &mut DynamicMessage, state: &CategoryState) -> Result<()> {
    set(response, "score", PV::U32(state.score))?;
    let mut milestones = Vec::with_capacity(state.reached_milestones.len());
    for milestone in &state.reached_milestones {
        let mut value = child(&response.descriptor(), "reached_milestones")?;
        put_uuid(&mut value, "milestone", &milestone.milestone)?;
        timestamp(&mut value, "reached_date", milestone.reached_at)?;
        milestones.push(PV::Message(value));
    }
    set(response, "reached_milestones", PV::List(milestones))
}
pub(super) fn unclaimed(response: &DynamicMessage, row: &UnclaimedReward) -> Result<DynamicMessage> {
    let mut value = child(&response.descriptor(), "rewards")?;
    let (field, id_field, id, milestone) = match &row.source {
        RewardSource::Achievement { achievement, milestone } => ("achievement_source", "achievement", achievement, milestone),
        RewardSource::Category { category, milestone } => ("category_source", "category", category, milestone),
    };
    let mut source = child(&value.descriptor(), field)?;
    put_uuid(&mut source, id_field, id)?;
    put_uuid(&mut source, "milestone", milestone)?;
    set(&mut value, field, PV::Message(source))?;
    let mut rewards = Vec::with_capacity(row.rewards.len());
    for reward in &row.rewards {
        let mut id = child(&value.descriptor(), "unclaimed_rewards")?;
        set(&mut id, "uuid", PV::Bytes(bytes::Bytes::copy_from_slice(reward)))?;
        rewards.push(PV::Message(id));
    }
    set(&mut value, "unclaimed_rewards", PV::List(rewards))?;
    // Earned entitlements do not expire, even when their definition expires.
    Ok(value)
}
fn notice(character: i64, payload: &DynamicMessage) -> Result<GatewayNotice> {
    GatewayNotice::new(Target::Character(u32::try_from(character)?), payload)
        .map_err(|error| anyhow::anyhow!("achievement notice: {error:?}"))
}
pub(crate) fn progressed_notice(character: i64, achievement: &Uuid, state: &Progress) -> Result<GatewayNotice> {
    let mut payload = named("eve_public.achievement.api.ProgressedNotice")?;
    put_uuid(&mut payload, "achievement", achievement)?;
    progress(&mut payload, "value", "items", state)?;
    notice(character, &payload)
}
pub(crate) fn completed_notice(character: i64, achievement: &Uuid) -> Result<GatewayNotice> {
    let mut payload = named("eve_public.achievement.api.CompletedNotice")?;
    put_uuid(&mut payload, "achievement", achievement)?;
    notice(character, &payload)
}
pub(crate) fn category_progressed_notice(character: i64, category: &Uuid, score: u32) -> Result<GatewayNotice> {
    let mut payload = named("eve_public.achievement.category.api.ProgressedNotice")?;
    put_uuid(&mut payload, "category", category)?;
    set(&mut payload, "score", PV::U32(score))?;
    notice(character, &payload)
}
pub(crate) fn achievement_milestone_notice(character: i64, achievement: &Uuid, milestone: &Uuid) -> Result<GatewayNotice> {
    let mut payload = named("eve_public.achievement.milestone.api.ReachedNotice")?;
    put_uuid(&mut payload, "achievement", achievement)?;
    put_uuid(&mut payload, "milestone", milestone)?;
    notice(character, &payload)
}
pub(crate) fn category_milestone_notice(character: i64, category: &Uuid, milestone: &Uuid) -> Result<GatewayNotice> {
    let mut payload = named("eve_public.achievement.category.milestone.api.ReachedNotice")?;
    put_uuid(&mut payload, "category", category)?;
    put_uuid(&mut payload, "milestone", milestone)?;
    notice(character, &payload)
}
pub(crate) fn version_notice(version: (u32, u32, u32), application: [u8; infinity_core::consts::UUID_LEN]) -> Result<GatewayNotice> {
    let mut payload = named("eve_public.achievement.definition.version.api.CheckVersionNotice")?;
    let mut value = child(&payload.descriptor(), "version")?;
    for (field, number) in [("major", version.0), ("minor", version.1), ("patch", version.2)] {
        set(&mut value, field, PV::U32(number))?;
    }
    set(&mut payload, "version", PV::Message(value))?;
    GatewayNotice::new(Target::ApplicationInstanceUuid(application.to_vec()), &payload)
        .map_err(|error| anyhow::anyhow!("achievement version notice: {error:?}"))
}
