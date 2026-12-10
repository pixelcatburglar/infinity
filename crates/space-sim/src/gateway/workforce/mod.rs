//! Authenticated workforce gateway orchestration through the retained Lua Registry.
//! Mirrors workforce/client/external_messenger.py. Rust owns decoding, live
//! authority and transactions; Lua claims only these four exact requests.
use std::sync::Arc;
use prost_reflect::DynamicMessage;
use infinity_service::{call::CallError, identity::Identity};
use crate::{lua::{self, gateway::{GatewayInvocationIdentity, GatewayMode, GatewayOperation}}, services::workforce::{self, Resources, model::Configuration}};
use super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::{self, nested}};
pub(crate) mod wire;
pub(crate) const GET_CONFIGURATION: &str = "eve_public.sovereignty.hub.workforce.api.GetConfigurationRequest";
pub(crate) const CONFIGURE: &str = "eve_public.sovereignty.hub.workforce.api.ConfigureRequest";
pub(crate) const GET_STATE: &str = "eve_public.sovereignty.hub.workforce.api.GetStateRequest";
pub(crate) const GET_HUBS: &str = "eve_public.sovereignty.hub.workforce.api.GetNetworkableHubsRequest";
const SUPPORTED: &[&str] = &[GET_CONFIGURATION, CONFIGURE, GET_STATE, GET_HUBS];
pub(crate) fn supported(name: &str) -> bool { SUPPORTED.contains(&name) }
fn bad() -> GatewayError { GatewayError::refusal(FailureCode::BadRequest) }
fn fault(error: impl std::fmt::Display) -> GatewayError { GatewayError::Internal(anyhow::anyhow!("{error}")) }
fn call_error(error: CallError) -> GatewayError {
    match error { CallError::Internal(error) => GatewayError::Internal(error), CallError::User { .. } => GatewayError::refusal(FailureCode::Forbidden) }
}
pub(super) fn validate() -> anyhow::Result<()> {
    for name in SUPPORTED { lua::content::protocol::gateway::descriptors(name)?; }
    message::named(wire::CONFIGURED)?;
    message::named(wire::STATE_CHANGED)?;
    Ok(())
}
pub(super) async fn handle(ctx: &HandlerContext<'_>, world: &Arc<crate::space::World>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let user = ctx.require_user()?;
    let identity = ctx.require_online()?;
    let hub = wire::id(request, "hub").map_err(|_| bad())?;
    let configuration = if name == CONFIGURE { Some(wire::decode(&message::msg_field(request, "configuration").ok_or_else(bad)?).map_err(|_| bad())?) } else { None };
    let name_owned = SUPPORTED.iter().copied().find(|candidate| *candidate == name).ok_or_else(bad)?;
    let mode = if name == CONFIGURE { GatewayMode::Commit } else { GatewayMode::Read };
    let resources = Resources { db: ctx.db.clone(), sde: world.sde().clone(), world: world.clone() };
    let operation: GatewayOperation = Box::new(move || Box::pin(execute(resources, identity, name_owned, hub, configuration)));
    if mode == GatewayMode::Read && !lua::enabled() { return operation().await; }
    lua::gateway::invoke_gateway(name, request, GatewayInvocationIdentity { user_id: Some(user), character_id: Some(identity.char_id), correlation_uuid: None }, mode, operation).await
}
async fn execute(resources: Resources, identity: Identity, name: &str, hub: i64, configuration: Option<Configuration>) -> Result<DynamicMessage, GatewayError> {
    let mut result = message::response_for(name).map_err(fault)?;
    match name {
        GET_CONFIGURATION => nested(&mut result, "configuration", wire::configuration(&workforce::get_configuration(resources, identity, hub).await.map_err(call_error)?).map_err(fault)?).map_err(fault)?,
        GET_STATE => nested(&mut result, "state", wire::state(&workforce::get_state(resources, identity, hub).await.map_err(call_error)?).map_err(fault)?).map_err(fault)?,
        GET_HUBS => wire::hubs(&mut result, &workforce::get_networkable_hubs(resources, identity, hub).await.map_err(call_error)?).map_err(fault)?,
        CONFIGURE => workforce::configure(resources, identity, hub, configuration.ok_or_else(bad)?).await.map_err(call_error)?,
        _ => return Err(bad()),
    }
    Ok(result)
}
#[cfg(all(test, feature = "tests-gateway", feature = "tests-content"))]
pub(crate) mod tests;
