//! Tactical-operation requests from `mercenaryden/client/request_messenger.py`.
//! Uses the shared activity service and embedded public descriptors; gameplay
//! validation and durable instance creation remain in that service.
use std::sync::Arc;
use prost_reflect::{DynamicMessage, Value};
use crate::{
    gateway::{context::HandlerContext, error::{FailureCode, GatewayError}, message},
    lua::{self, gateway::{GatewayInvocationIdentity, GatewayMode, GatewayOperation}},
    services::mercenary_dens::{activities as service, model::Resources},
};
use super::{activity_wire, bad, fault};

pub(crate) const ALL: &str = "eve_public.sovereignty.mercenaryden.activity.api.GetAllRequest";
pub(crate) const FOR_DEN: &str = "eve_public.sovereignty.mercenaryden.activity.api.GetForMercenaryDenRequest";
pub(crate) const START: &str = "eve_public.sovereignty.mercenaryden.activity.api.StartRequest";
pub(crate) const CAPACITY: &str = "eve_public.sovereignty.mercenaryden.activity.api.GetCapacityRequest";
const SUPPORTED: &[&str] = &[ALL, FOR_DEN, START, CAPACITY];

pub(super) fn supported(name: &str) -> bool { SUPPORTED.contains(&name) }
pub(super) fn validate() -> anyhow::Result<()> {
    for &name in SUPPORTED { lua::content::protocol::gateway::descriptors(name)?; }
    for name in ["Added", "Started", "Completed", "Removed"] {
        message::named(&format!("eve_public.sovereignty.mercenaryden.activity.api.{name}Notice"))?;
    }
    Ok(())
}
fn error(error: service::Error) -> GatewayError {
    match error {
        service::Error::NotFound => GatewayError::refusal(FailureCode::NotFound),
        service::Error::Conflict => GatewayError::refusal(FailureCode::Conflict),
        service::Error::Forbidden => GatewayError::refusal(FailureCode::Forbidden),
        service::Error::Internal(error) => match error {
            infinity_service::call::CallError::Internal(error) => GatewayError::Internal(error),
            error => fault(format!("activity service internal failure: {error:?}")),
        },
    }
}
pub(super) async fn handle(ctx: &HandlerContext<'_>, world: &Arc<crate::space::World>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let user = ctx.require_user()?;
    let identity = ctx.require_online()?;
    let name = SUPPORTED.iter().copied().find(|value| *value == name).ok_or_else(bad)?;
    let den = if name == FOR_DEN { Some(super::id(request, "mercenary_den")?) } else { None };
    let activity = if name == START { Some(activity_wire::uuid(request)?) } else { None };
    let resources = Resources { db: ctx.db.clone(), sde: world.sde().clone(), world: world.clone() };
    // Queries can settle persisted generation/expiry clocks and queue notices.
    let mode = GatewayMode::Commit;
    let invoke: GatewayOperation = Box::new(move || Box::pin(async move {
        let mut response = message::response_for(name).map_err(fault)?;
        match name {
            ALL => {
                let activities = service::list_all(resources, identity).await.map_err(error)?;
                activity_wire::list(&mut response, &activities).map_err(fault)?;
            }
            FOR_DEN => {
                let (activities, next) = service::for_den(resources, identity, den.ok_or_else(bad)?).await.map_err(error)?;
                activity_wire::list(&mut response, &activities).map_err(fault)?;
                message::timestamp(&mut response, "next_generation_at", next).map_err(fault)?;
            }
            START => {
                let activity = service::start(resources, identity, activity.ok_or_else(bad)?).await.map_err(error)?;
                message::nested(&mut response, "attributes", activity_wire::attributes(&activity).map_err(fault)?).map_err(fault)?;
            }
            CAPACITY => {
                let capacity = service::capacity().map_err(error)?;
                message::set(&mut response, "capacity", Value::U32(u32::try_from(capacity).map_err(fault)?)).map_err(fault)?;
            }
            _ => return Err(bad()),
        }
        Ok(response)
    }));
    lua::gateway::invoke_gateway(name, request, GatewayInvocationIdentity { user_id: Some(user), character_id: Some(identity.char_id), correlation_uuid: None }, mode, invoke).await
}
