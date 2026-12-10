//! Administrative mercenary-den level changes.
//! Mirrors mercenaryden/api/admin descriptors. Trusted online GM admission and
//! the service's persisted account-role check both apply; the shared transition
//! settles production/evolution and reconciles workforce in its one transaction.
use prost_reflect::DynamicMessage;
use infinity_service::identity::Identity;
use crate::services::mercenary_dens::{model::Resources, transitions};
use super::{ANARCHY, DEVELOPMENT, bad, call_error, fault, wire};
use crate::gateway::{context::HandlerContext, error::{FailureCode, GatewayError}, message};

pub(super) fn level(ctx: &HandlerContext<'_>, name: &str, request: &DynamicMessage) -> Result<i64, GatewayError> {
    let session = ctx.world.online_session(ctx.identity.char_id).ok_or_else(|| GatewayError::refusal(FailureCode::Forbidden))?;
    if session.role & infinity_core::consts::ROLE_GML == 0 { return Err(GatewayError::refusal(FailureCode::Forbidden)); }
    let field = if name == ANARCHY { "anarchy_level" } else { "development_level" };
    request.get_field_by_name(field).and_then(|v| v.as_u32()).map(i64::from).ok_or_else(bad)
}
pub(super) async fn execute(resources: Resources, identity: Identity, name: &str, item: i64, level: i64, response: &mut DynamicMessage) -> Result<(), GatewayError> {
    let projection = transitions::modify(resources, identity, item, if name == DEVELOPMENT { Some(level) } else { None }, if name == ANARCHY { Some(level) } else { None }).await.map_err(call_error)?;
    message::nested(response, "simulation", wire::simulation(&projection).map_err(fault)?).map_err(fault)
}
