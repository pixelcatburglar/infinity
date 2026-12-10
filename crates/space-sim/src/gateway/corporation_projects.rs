//! Corporation project namespace reservation and one-shot Lua gateway authority.
//! Mirrors goalMessenger requests and original goal descriptors. Service kernels
//! own stored projects, current authorization, exact funding and terminal fences.
pub(crate) mod model;
mod decode;
mod wire;
use std::sync::Arc;
use prost_reflect::DynamicMessage;
use super::{context::HandlerContext, error::{FailureCode, GatewayError}, message};
use crate::{lua::{self, content::corporation_projects::NAMESPACE, gateway::{GatewayInvocationIdentity, GatewayMode, GatewayOperation}}, services::projects::{self, Error, Resources}, space::World};
pub(crate) const REQUESTS: &[&str] = &[
    "eve_public.goal.api.GetRequest", "eve_public.goal.api.GetCapacityRequest",
    "eve_public.goal.api.CreateRequest", "eve_public.goal.api.CloseRequest",
    "eve_public.goal.api.DeleteRequest", "eve_public.goal.api.SetCurrentProgressRequest",
    "eve_public.corporationgoal.api.GetActiveRequest", "eve_public.corporationgoal.api.GetInactiveRequest",
    "eve_public.corporationgoal.api.GetMineWithRewardsRequest",
    "eve_public.corporationgoal.api.GetMyContributorSummaryForGoalRequest",
    "eve_public.corporationgoal.api.GetContributorSummariesForGoalRequest",
    "eve_public.corporationgoal.api.RedeemMyRewardsRequest",
];
pub(crate) fn supported(name: &str) -> bool { REQUESTS.contains(&name) }
pub(super) fn owns(name: &str) -> bool { name.starts_with("eve_public.goal.api.") || name.starts_with("eve_public.corporationgoal.api.") }
pub(super) fn validate() -> anyhow::Result<()> {
    for name in REQUESTS {
        anyhow::ensure!(message::message(name).is_some(), "missing project request {name}");
        let response = message::response_name(name).ok_or_else(|| anyhow::anyhow!("invalid request name"))?;
        anyhow::ensure!(message::message(&response).is_some(), "missing project response {response}");
    }
    for (name, fields) in [
        ("eve_public.goal.api.CreatedNotice", &["id", "goal"][..]),
        ("eve_public.goal.api.DeletedNotice", &["goal"][..]),
        ("eve_public.goal.api.ClosedNotice", &["goal", "closer"][..]),
        ("eve_public.goal.api.CompletedNotice", &["goal"][..]),
        ("eve_public.goal.api.ProgressedNotice", &["goal", "current_progress"][..]),
        ("eve_public.corporationgoal.api.ExpiredNotice", &["goal"][..]),
        ("eve_public.corporationgoal.api.RedeemedNotice", &["goal", "quantity"][..]),
        ("eve_public.goal.contribution.api.ContributedNotice", &["timestamp", "contributor", "goal", "previous_progress", "current_progress"][..]),
    ] {
        let descriptor = message::message(name).ok_or_else(|| anyhow::anyhow!("missing project notice {name}"))?;
        anyhow::ensure!(fields.iter().all(|field| descriptor.get_field_by_name(field).is_some()), "incompatible project notice {name}");
    }
    Ok(())
}
fn invalid() -> GatewayError { GatewayError::refusal(FailureCode::BadRequest) }
fn error(error: Error) -> GatewayError {
    match error {
        Error::Invalid => invalid(), Error::Forbidden => GatewayError::refusal(FailureCode::Forbidden),
        Error::NotFound => GatewayError::refusal(FailureCode::NotFound), Error::Conflict => GatewayError::refusal(FailureCode::Conflict),
        Error::Capacity => GatewayError::Refused { code: FailureCode::BadRequest, message: "at capacity of active goals" },
        Error::InsufficientFunds => GatewayError::Refused { code: FailureCode::BadRequest, message: "unable to reserve backing asset for the rewards specified" },
        Error::WalletAccessForbidden => GatewayError::Refused { code: FailureCode::Forbidden, message: "unable to reserve backing asset for the rewards specified" },
        Error::Unavailable => GatewayError::refusal(FailureCode::NotImplemented),
        Error::Internal(error) => GatewayError::Internal(anyhow::anyhow!("{error:?}")),
    }
}
pub(crate) fn encode_notice(notice: &model::Notice) -> Result<DynamicMessage, GatewayError> { wire::notice(notice).map_err(GatewayError::Internal) }
pub(super) async fn handle(ctx: &HandlerContext<'_>, world: &Arc<World>, name: &str, request: &DynamicMessage, correlation: &[u8]) -> Result<DynamicMessage, GatewayError> {
    handle_at(ctx, world, name, request, correlation, infinity_core::time::filetime_now()).await
}
pub(super) async fn handle_at(ctx: &HandlerContext<'_>, world: &Arc<World>, name: &str, request: &DynamicMessage, correlation: &[u8], at: i64) -> Result<DynamicMessage, GatewayError> {
    let user = ctx.require_user()?;
    let identity = ctx.require_online()?;
    let name = REQUESTS.iter().copied().find(|candidate| *candidate == name).ok_or_else(|| GatewayError::refusal(FailureCode::NotImplemented))?;
    let pin = lua::content_policy(NAMESPACE).map_err(|e| GatewayError::Internal(anyhow::anyhow!("{e:?}")))?;
    let definitions = pin.corporation_projects().ok_or_else(|| GatewayError::Internal(anyhow::anyhow!("missing project policy")))?;
    let operation = decode::decode(name, request, definitions).map_err(|_| invalid())?;
    let mode = match &operation { model::Request::Get(_) | model::Request::Capacity | model::Request::Active(_) | model::Request::Inactive { .. } | model::Request::Mine(_) | model::Request::MySummary(_) | model::Request::Contributors { .. } => GatewayMode::Read, _ => GatewayMode::Commit };
    let application = ctx.application_instance_uuid.ok_or_else(invalid)?;
    let invocation = GatewayInvocationIdentity { user_id: Some(user), character_id: Some(identity.char_id), correlation_uuid: correlation.try_into().ok() };
    let mut resources = Resources::from_world(world).map_err(error)?;
    resources.request_policy = Some(pin.clone());
    let operation: GatewayOperation = Box::new(move || Box::pin(async move {
        let result = projects::gateway::execute(resources, identity, user, application, operation, at).await.map_err(error)?;
        wire::response(name, result).map_err(GatewayError::Internal)
    }));
    pin.project_gateway(name, request, invocation, mode, operation).await
}
#[cfg(all(test, feature = "tests-social"))]
pub(crate) mod tests;
