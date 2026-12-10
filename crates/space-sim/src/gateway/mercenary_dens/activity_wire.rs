//! Frozen tactical-operation protobuf projections and notice payloads.
//! Mirrors `mercenaryden/client/data/activity.py` and `notice_listener.py` using
//! embedded descriptors and persisted activity/reward identities. No current
//! template lookup or synthetic reward defaults are used at the wire boundary.
use anyhow::Result;
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use crate::{gateway::{error::GatewayError, message::{self, child, nested, sequential, set, timestamp}}, services::mercenary_dens::activities::{Activity, Uuid}};

pub(super) fn uuid(request: &DynamicMessage) -> Result<Uuid, GatewayError> {
    let id = message::msg_field(request, "id").ok_or_else(super::bad)?;
    id.get_field_by_name("uuid").and_then(|value| value.as_bytes().and_then(|bytes| bytes.as_ref().try_into().ok())).ok_or_else(super::bad)
}
fn identifier(parent: &mut DynamicMessage, id: &Uuid) -> Result<()> {
    let mut value = child(&parent.descriptor(), "id")?;
    set(&mut value, "uuid", Value::Bytes(bytes::Bytes::copy_from_slice(id)))?;
    nested(parent, "id", value)
}
pub(crate) fn impacts(parent: &mut DynamicMessage, development: i64, anarchy: i64, infomorphs: i64) -> Result<()> {
    set(parent, "development_impact", Value::I32(i32::try_from(development)?))?;
    set(parent, "anarchy_impact", Value::I32(i32::try_from(anarchy)?))?;
    set(parent, "infomorph_bonus", Value::U32(u32::try_from(infomorphs)?))
}
pub(crate) fn attributes(activity: &Activity) -> Result<DynamicMessage> {
    let mut value = message::named("eve_public.sovereignty.mercenaryden.activity.Attributes")?;
    let mut template = child(&value.descriptor(), "activitytemplate")?;
    for (field, id) in [("name", activity.name_id), ("description", activity.description_id), ("dungeon", activity.dungeon_id)] {
        sequential(&mut template, field, u64::try_from(id)?)?;
    }
    impacts(&mut template, activity.development_impact, activity.anarchy_impact, activity.infomorph_bonus)?;
    nested(&mut value, "activitytemplate", template)?;
    sequential(&mut value, "mercenary_den", u64::try_from(activity.den_id)?)?;
    sequential(&mut value, "solar_system", u64::try_from(activity.system_id)?)?;
    set(&mut value, "started", Value::Bool(activity.started))?;
    timestamp(&mut value, "expiry", activity.expires_at)?;
    Ok(value)
}
pub(super) fn list(response: &mut DynamicMessage, activities: &[Activity]) -> Result<()> {
    let mut entries = Vec::with_capacity(activities.len());
    for activity in activities {
        let mut entry = child(&response.descriptor(), "activities")?;
        identifier(&mut entry, &activity.id)?;
        nested(&mut entry, "attributes", attributes(activity)?)?;
        entries.push(Value::Message(entry));
    }
    set(response, "activities", Value::List(entries))
}
fn notice(name: &str, id: &Uuid) -> Result<DynamicMessage> {
    let mut value = message::named(&format!("eve_public.sovereignty.mercenaryden.activity.api.{name}Notice"))?;
    identifier(&mut value, id)?;
    Ok(value)
}
fn full_notice(name: &str, activity: &Activity) -> Result<DynamicMessage> {
    let mut value = notice(name, &activity.id)?;
    nested(&mut value, "activity", attributes(activity)?)?;
    Ok(value)
}
pub(crate) fn added(activity: &Activity) -> Result<DynamicMessage> {
    let mut value = full_notice("Added", activity)?;
    sequential(&mut value, "solar_system", u64::try_from(activity.system_id)?)?;
    Ok(value)
}
pub(crate) fn started(activity: &Activity) -> Result<DynamicMessage> { full_notice("Started", activity) }
pub(crate) fn completed(den: i64, id: &Uuid, development: i64, anarchy: i64, infomorphs: i64) -> Result<DynamicMessage> {
    let mut value = notice("Completed", id)?;
    sequential(&mut value, "mercenary_den", u64::try_from(den)?)?;
    impacts(&mut value, development, anarchy, infomorphs)?;
    Ok(value)
}
pub(crate) fn removed(den: i64, id: &Uuid) -> Result<DynamicMessage> {
    let mut value = notice("Removed", id)?;
    sequential(&mut value, "mercenary_den", u64::try_from(den)?)?;
    Ok(value)
}
