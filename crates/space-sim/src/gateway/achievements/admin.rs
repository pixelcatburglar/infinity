//! Own-character administrative achievement requests from the QA messenger.
//! Uses trusted live QA role and service-side persisted authority checks.
//! Reset keeps permanent claims and delivered assets; it sends no legacy reset.
use prost_reflect::DynamicMessage;
use infinity_core::consts::ROLE_QA;
use crate::services::achievements::{admin, AdminCommand, AdminProgress};
use super::{wire, error, bad};
use super::super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::{msg_field, response_for}};

pub(super) async fn handle(ctx: &HandlerContext<'_>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let identity = ctx.require_online()?;
    let user = ctx.require_user()?;
    ctx.world.online_session(identity.char_id)
        .filter(|session| session.user_id == Some(user) && session.role & ROLE_QA != 0)
        .ok_or_else(|| GatewayError::refusal(FailureCode::Forbidden))?;
    let command = if name.ends_with(".ResetAllRequest") { AdminCommand::ResetAll } else {
        let achievement = wire::uuid(request, "achievement").ok_or_else(bad)?;
        match name.rsplit('.').next().unwrap_or_default() {
            "ResetRequest" => AdminCommand::Reset(achievement),
            "CompleteRequest" => AdminCommand::Complete(achievement),
            "AddProgressRequest" => {
                let progress = if request.has_field_by_name("progress_delta") {
                    AdminProgress::Cumulative(request.get_field_by_name("progress_delta").and_then(|v| v.as_u64()).ok_or_else(bad)?)
                } else if request.has_field_by_name("checklist") {
                    let checklist = msg_field(request, "checklist").ok_or_else(bad)?;
                    AdminProgress::Checklist(wire::read_checklist(&checklist).map_err(|_| bad())?)
                } else if request.has_field_by_name("unique_item_count") {
                    AdminProgress::Set(request.get_field_by_name("unique_item_count").and_then(|v| v.as_u64()).ok_or_else(bad)?)
                } else { return Err(bad()); };
                AdminCommand::AddProgress { achievement, progress }
            }
            _ => return Err(bad()),
        }
    };
    admin::apply(ctx.db, ctx.world, &identity, user, command).await.map_err(error)?;
    response_for(name).map_err(GatewayError::Internal)
}
