//! Title identifier, equipped oneof and notice encoding for the title repository.
//! Uses canonical embedded descriptors only; owns no persistent state.
use anyhow::{Context, Result};
use prost_reflect::{DynamicMessage, ReflectMessage, Value as PV};
use infinity_content::character_titles::TitleId;
use infinity_wire::protocol::target_group::Target;
use super::super::{message::{child, identifier, msg_field, named, set}, notices::GatewayNotice};

pub(crate) fn title(request: &DynamicMessage, field: &str) -> Option<TitleId> {
    let id = msg_field(request, field)?;
    id.get_field_by_name("uuid")?.as_bytes()?.as_ref().try_into().ok()
}
pub(crate) fn title_value(desc: &prost_reflect::MessageDescriptor, field: &str, id: &[u8]) -> Result<DynamicMessage> {
    let mut value = child(desc, field)?;
    set(&mut value, "uuid", PV::Bytes(bytes::Bytes::copy_from_slice(id)))?;
    Ok(value)
}
pub(crate) fn put_title(parent: &mut DynamicMessage, field: &str, id: &[u8]) -> Result<()> {
    let value = title_value(&parent.descriptor(), field, id)?;
    set(parent, field, PV::Message(value))
}
pub(crate) fn equipped(parent: &mut DynamicMessage, id: Option<&[u8]>) -> Result<()> {
    if let Some(id) = id { put_title(parent, "title", id) } else { set(parent, "no_title", PV::Bool(true)) }
}
fn target(character: i64) -> Result<Target> { Ok(Target::Character(u32::try_from(character)?)) }
fn notice(character: i64, payload: &DynamicMessage) -> Result<GatewayNotice> {
    GatewayNotice::new(target(character)?, payload).map_err(|e| anyhow::anyhow!("title notice: {e:?}"))
}
pub(crate) fn ownership_notice(kind: &str, character: i64, title: &TitleId) -> Result<GatewayNotice> {
    let mut payload = named(&format!("eve_public.cosmetic.character.title.api.{kind}"))?;
    put_title(&mut payload, "title", title)?;
    notice(character, &payload)
}
pub(crate) fn set_notice(character: i64, title: Option<&TitleId>) -> Result<GatewayNotice> {
    let mut payload = named("eve_public.cosmetic.character.title.api.SetNotice")?;
    let id = identifier(&payload.descriptor(), "character", PV::U32(u32::try_from(character)?))?;
    set(&mut payload, "character", PV::Message(id))?;
    equipped(&mut payload, title.map(|id| id.as_slice()))?;
    Ok(notice(character, &payload)?.observed_title(character))
}
pub(super) fn version_notice(version: (u32, u32, u32), application: [u8; 16]) -> Result<GatewayNotice> {
    let mut payload = named("eve_public.cosmetic.character.title.definition.version.api.CheckVersionNotice")?;
    let mut value = child(&payload.descriptor(), "version")?;
    for (field, number) in [("major", version.0), ("minor", version.1), ("patch", version.2)] { set(&mut value, field, PV::U32(number))?; }
    set(&mut payload, "version", PV::Message(value))?;
    GatewayNotice::new(Target::ApplicationInstanceUuid(application.to_vec()), &payload).map_err(|e| anyhow::anyhow!("title version notice: {e:?}"))
}
pub(in crate::gateway) fn validate() -> Result<()> {
    let mut response = super::super::message::response_for("eve_public.cosmetic.character.title.api.GetEquippedForCharacterRequest")?;
    equipped(&mut response, None)?;
    equipped(&mut response, Some(&[1; 16]))?;
    let desc = response.descriptor();
    let oneof = desc.get_field_by_name("title").and_then(|field| field.containing_oneof()).context("missing title oneof")?;
    anyhow::ensure!(desc.get_field_by_name("no_title").and_then(|field| field.containing_oneof()).as_ref() == Some(&oneof), "invalid equipped oneof");
    for name in ["GrantedNotice", "RevokedNotice"] { ownership_notice(name, 1, &[1; 16])?; }
    set_notice(1, None)?;
    set_notice(1, Some(&[1; 16]))?;
    version_notice((1, 0, 0), [1; 16]).context("title version descriptor")?;
    Ok(())
}
