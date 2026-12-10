//! Four exact sovereignty upgrade gateway requests through the shared Lua host.
//! Mirrors `sovereignty/upgrades/client/external_messenger.py`. Rust checks wire
//! shapes and delegates authority, custody, allocation and settlement to the one
//! transactional service. No unsolicited UninstalledNotice is produced.
use std::sync::Arc;
use prost_reflect::{DynamicMessage, Value};
use infinity_service::{call::CallError, identity::Identity};
use infinity_wire::protocol::target_group::Target;
use crate::{lua::{self, gateway::{GatewayInvocationIdentity, GatewayMode, GatewayOperation}},
    services::sov_upgrades::{self, model::{Resources, HubUpgrades, UpgradeConfiguration}},
    lua::content::sov_upgrades::Definitions};
use super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::{self, nested, set}, notices::GatewayNotice};
pub(crate) mod wire;
pub(crate) const DEFINITIONS: &str = "eve_public.sovereignty.hub.upgrade.api.GetDefinitionsRequest";
pub(crate) const GET: &str = "eve_public.sovereignty.hub.upgrade.api.GetHubUpgradesRequest";
pub(crate) const CONFIGURE: &str = "eve_public.sovereignty.hub.upgrade.api.ProcessConfigurationRequest";
pub(crate) const UNINSTALL: &str = "eve_public.sovereignty.hub.upgrade.api.UninstallRequest";
const SUPPORTED: &[&str] = &[DEFINITIONS, GET, CONFIGURE, UNINSTALL];
pub(crate) fn supported(name: &str) -> bool { SUPPORTED.contains(&name) }
pub(super) fn bad() -> GatewayError { GatewayError::refusal(FailureCode::BadRequest) }
pub(super) fn fault(error: impl std::fmt::Display) -> GatewayError { GatewayError::Internal(anyhow::anyhow!("{error}")) }
pub(super) fn call_error(error: CallError) -> GatewayError {
    match error {
        CallError::Internal(error) => GatewayError::Internal(error),
        CallError::User { dict, .. } => {
            let text = dict.iter().find(|(key, _)| key == "notify").and_then(|(_, value)| value.as_text());
            let code = match text.as_deref() {
                Some(infinity_core::messages::sov_upgrades::BAD_REQUEST) => FailureCode::BadRequest,
                Some(infinity_core::messages::sov_upgrades::NOT_FOUND) => FailureCode::NotFound,
                Some(infinity_core::messages::sov_upgrades::CONFLICT) => FailureCode::Conflict,
                _ => FailureCode::Forbidden,
            };
            GatewayError::refusal(code)
        }
    }
}
pub(super) fn validate() -> anyhow::Result<()> {
    for name in SUPPORTED { lua::content::protocol::gateway::descriptors(name)?; }
    message::named(wire::CONFIGURED)?;
    message::named(wire::SIMULATED)?;
    Ok(())
}
enum Operation { Definitions, Get(i64), Configure(i64, Vec<i64>, Vec<UpgradeConfiguration>), Uninstall(i64, i32) }
fn decode(name: &str, request: &DynamicMessage) -> Result<Operation, GatewayError> {
    Ok(match name {
        DEFINITIONS => Operation::Definitions,
        GET => Operation::Get(wire::id(request, "hub").map_err(|_| bad())?),
        CONFIGURE => {
            let hub = wire::id(request, "hub").map_err(|_| bad())?;
            let (items, configuration) = wire::decode_configuration(request).map_err(|_| bad())?;
            Operation::Configure(hub, items, configuration)
        }
        UNINSTALL => {
            let upgrade = message::msg_field(request, "upgrade").ok_or_else(bad)?;
            Operation::Uninstall(wire::id(&upgrade, "hub").map_err(|_| bad())?,
                i32::try_from(wire::id(&upgrade, "upgrade_type").map_err(|_| bad())?).map_err(|_| bad())?)
        }
        _ => return Err(bad()),
    })
}
pub(super) async fn handle(ctx: &HandlerContext<'_>, world: &Arc<crate::space::World>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let user = ctx.require_user()?;
    let identity = ctx.require_online()?;
    let decoded = decode(name, request)?;
    let mode = match &decoded { Operation::Definitions | Operation::Get(_) => GatewayMode::Read, _ => GatewayMode::Commit };
    let name_owned = SUPPORTED.iter().copied().find(|candidate| *candidate == name).ok_or_else(bad)?;
    let resources = Resources { db: ctx.db.clone(), world: world.clone(), sde: world.sde().clone() };
    let definitions = if matches!(&decoded, Operation::Definitions) { Some(lua::current_sov_upgrades().map_err(call_error)?) } else { None };
    let operation: GatewayOperation = Box::new(move || Box::pin(execute(resources, identity, name_owned, decoded, definitions)));
    if mode == GatewayMode::Read && !lua::enabled() { return operation().await; }
    lua::gateway::invoke_gateway(name, request, GatewayInvocationIdentity { user_id: Some(user), character_id: Some(identity.char_id), correlation_uuid: None }, mode, operation).await
}
async fn execute(resources: Resources, identity: Identity, name: &str, operation: Operation, definitions: Option<Arc<Definitions>>) -> Result<DynamicMessage, GatewayError> {
    let mut result = message::response_for(name).map_err(fault)?;
    let state = match operation {
        Operation::Definitions => {
            let definitions = definitions.ok_or_else(|| fault("missing upgrade package"))?;
            let values = definitions.upgrades.iter().map(|definition| wire::definition(definition).map(Value::Message)).collect::<anyhow::Result<Vec<_>>>().map_err(fault)?;
            set(&mut result, "definitions", Value::List(values)).map_err(fault)?;
            None
        }
        Operation::Get(hub) => Some(sov_upgrades::queries::get_hub_upgrades(resources, identity, hub).await.map_err(call_error)?),
        Operation::Configure(hub, items, configuration) => Some(sov_upgrades::operations::process_configuration(resources, identity, hub, items, configuration).await.map_err(call_error)?),
        Operation::Uninstall(hub, type_id) => { sov_upgrades::operations::uninstall(resources, identity, hub, type_id).await.map_err(call_error)?; None }
    };
    if let Some(state) = state {
        let definitions = lua::retained_sov_upgrades(&state.definition_version).map_err(call_error)?;
        nested(&mut result, "hub_upgrades", wire::hub_upgrades(&state, &definitions).map_err(fault)?).map_err(fault)?;
    }
    Ok(result)
}
pub(crate) fn configured(target: Target, state: &HubUpgrades, definitions: &Definitions) -> anyhow::Result<GatewayNotice> {
    GatewayNotice::new(target, &wire::notice(wire::CONFIGURED, state, definitions)?)
        .map_err(|error| anyhow::anyhow!("upgrade notice: {error:?}"))
}
pub(crate) fn simulated(target: Target, state: &HubUpgrades, definitions: &Definitions) -> anyhow::Result<GatewayNotice> {
    GatewayNotice::new(target, &wire::notice(wire::SIMULATED, state, definitions)?)
        .map_err(|error| anyhow::anyhow!("upgrade notice: {error:?}"))
}
#[cfg(all(test, feature = "tests-gateway"))]
mod tests;
