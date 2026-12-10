//! Personal mercenary-den responses, tactical operations and administration.
//! Mirrors `sovereignty/mercenaryden/client/request_messenger.py` and the
//! administrative descriptors. Authority, frozen activity projections and
//! settlement belong to the shared mercenary-den service.
pub(crate) mod wire;
mod admin;
mod activities;
pub(crate) mod activity_wire;
use std::sync::Arc;
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use infinity_service::call::CallError;
use crate::{lua::{self, gateway::{GatewayInvocationIdentity, GatewayMode, GatewayOperation}}, services::mercenary_dens::{self, model::Resources}};
use super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::{self, child, set}};

pub(crate) const GET: &str = "eve_public.sovereignty.mercenaryden.api.GetAsOwnerRequest";
pub(crate) const OWNED: &str = "eve_public.sovereignty.mercenaryden.api.GetAllOwnedRequest";
pub(crate) const MAXIMUM: &str = "eve_public.sovereignty.mercenaryden.api.GetMaximumForCharacterRequest";
pub(crate) const ANARCHY: &str = "eve_public.sovereignty.mercenaryden.api.admin.ModifyAnarchyLevelRequest";
pub(crate) const DEVELOPMENT: &str = "eve_public.sovereignty.mercenaryden.api.admin.ModifyDevelopmentLevelRequest";
const SUPPORTED: &[&str] = &[GET, OWNED, MAXIMUM, ANARCHY, DEVELOPMENT];
pub(crate) fn supported(name: &str) -> bool { SUPPORTED.contains(&name) || activities::supported(name) }
fn bad() -> GatewayError { GatewayError::refusal(FailureCode::BadRequest) }
fn fault(error: impl std::fmt::Display) -> GatewayError { GatewayError::Internal(anyhow::anyhow!("{error}")) }
fn call_error(error: CallError) -> GatewayError {
    match error {
        CallError::Internal(error) => GatewayError::Internal(error),
        CallError::User { dict, .. } => {
            let missing = dict.iter().any(|(key, value)| key == "notify" && value.as_text().as_deref() == Some(infinity_core::messages::mercenary_dens::NOT_FOUND));
            GatewayError::refusal(if missing { FailureCode::NotFound } else { FailureCode::Forbidden })
        }
    }
}
pub(super) fn validate() -> anyhow::Result<()> {
    for &name in SUPPORTED { lua::content::protocol::gateway::descriptors(name)?; }
    for name in ["EvolutionStateChanged", "DefinitionsUpdated"] {
        message::named(&format!("eve_public.sovereignty.mercenaryden.api.{name}Notice"))?;
    }
    activities::validate()?;
    Ok(())
}
fn id(request: &DynamicMessage, field: &str) -> Result<i64, GatewayError> {
    let identifier = message::msg_field(request, field).ok_or_else(bad)?;
    identifier.get_field_by_name("sequential").and_then(|v| v.as_u64())
        .and_then(|v| i64::try_from(v).ok()).filter(|v| *v > 0).ok_or_else(bad)
}
pub(super) async fn handle(ctx: &HandlerContext<'_>, world: &Arc<crate::space::World>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    if activities::supported(name) { return activities::handle(ctx, world, name, request).await; }
    let user = ctx.require_user()?;
    let identity = ctx.require_online()?;
    let name = SUPPORTED.iter().copied().find(|value| *value == name).ok_or_else(bad)?;
    let item = match name { GET => Some(id(request, "id")?), ANARCHY | DEVELOPMENT => Some(id(request, "mercenary_den")?), _ => None };
    let level = if matches!(name, ANARCHY | DEVELOPMENT) {
        Some(admin::level(ctx, name, request)?)
    } else { None };
    let resources = Resources { db: ctx.db.clone(), sde: world.sde().clone(), world: world.clone() };
    let mode = if level.is_some() { GatewayMode::Commit } else { GatewayMode::Read };
    let invoke: GatewayOperation = Box::new(move || Box::pin(async move {
        let mut response = message::response_for(name).map_err(fault)?;
        match name {
            GET => {
                let projection = mercenary_dens::queries::owner(resources, identity, item.ok_or_else(bad)?).await.map_err(call_error)?
                    .ok_or_else(|| GatewayError::refusal(FailureCode::NotFound))?;
                wire::owner(&mut response, &projection).map_err(fault)?;
            }
            OWNED => {
                let ids = mercenary_dens::queries::owned(&resources.db, identity.char_id).await.map_err(call_error)?;
                let mut values = Vec::with_capacity(ids.len());
                for id in ids {
                    let mut entry = child(&response.descriptor(), "id").map_err(fault)?;
                    set(&mut entry, "sequential", Value::U64(u64::try_from(id).map_err(fault)?)).map_err(fault)?;
                    values.push(Value::Message(entry));
                }
                set(&mut response, "id", Value::List(values)).map_err(fault)?;
            }
            MAXIMUM => {
                let (current, absolute) = mercenary_dens::authority::maximum(&resources.db, &resources.sde, identity.char_id, infinity_core::time::filetime_now()).await.map_err(call_error)?;
                for (field, value) in [("current_maximum", current), ("absolute_maximum", absolute)] {
                    set(&mut response, field, Value::U32(u32::try_from(value).map_err(fault)?)).map_err(fault)?;
                }
            }
            ANARCHY | DEVELOPMENT => {
                admin::execute(resources, identity, name, item.ok_or_else(bad)?, level.ok_or_else(bad)?, &mut response).await?;
            }
            _ => return Err(bad()),
        }
        Ok(response)
    }));
    if mode == GatewayMode::Read && !lua::enabled() { return invoke().await; }
    lua::gateway::invoke_gateway(name, request, GatewayInvocationIdentity { user_id: Some(user), character_id: Some(identity.char_id), correlation_uuid: None }, mode, invoke).await
}

#[cfg(all(test, any(feature = "tests-services", feature = "tests-gateway")))]
pub(crate) mod tests;
