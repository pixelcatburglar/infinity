//! GM title grant/revoke requests, scoped to the authenticated active character.
//! Mirrors TitleRequestMessenger admin methods. The trusted live session role
//! and current database account role must both authorize the operation.
use prost_reflect::DynamicMessage;
use infinity_core::consts::ROLE_GML;
use super::{wire, error};
use super::super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::response_for};
use crate::services::character_titles::{self, Change};

pub(in crate::gateway) async fn handle(ctx: &HandlerContext<'_>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let identity = ctx.require_online()?;
    let user = ctx.require_user()?;
    let session = ctx.world.online_session(identity.char_id)
        .filter(|session| session.user_id == Some(user) && session.character_id == identity.char_id && session.role & ROLE_GML != 0)
        .ok_or_else(|| GatewayError::refusal(FailureCode::Forbidden))?;
    let title = wire::title(request, "id").ok_or_else(|| GatewayError::refusal(FailureCode::BadRequest))?;
    let change = match name.rsplit('.').next().unwrap_or_default() {
        "GrantRequest" => Change::Grant(title),
        "RevokeRequest" => Change::Revoke(title),
        _ => return Err(GatewayError::refusal(FailureCode::BadRequest)),
    };
    character_titles::change(ctx.db, ctx.world, session.character_id, user, change).await.map_err(error)?;
    response_for(name).map_err(GatewayError::Internal)
}
