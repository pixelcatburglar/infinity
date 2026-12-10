//! Achievement state encoding for AchievementStateAttributes.from_proto.
//! Reads durable service state and immutable definitions; category identifiers
//! are deliberately not accepted by this achievement-only query.
use prost_reflect::DynamicMessage;
use super::{wire, error, bad};
use super::super::{context::HandlerContext, error::GatewayError, message::response_for};
use crate::services::achievements::queries;

pub(super) async fn handle(ctx: &HandlerContext<'_>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let character = ctx.require_character()?.char_id;
    let id = wire::uuid(request, "achievement").ok_or_else(bad)?;
    let state = queries::get_achievement(ctx.db, ctx.sde, character, id).await.map_err(error)?;
    let mut response = response_for(name).map_err(GatewayError::Internal)?;
    wire::achievement_state(&mut response, &state).map_err(GatewayError::Internal)?;
    definition_sync(ctx)?;
    Ok(response)
}

pub(super) fn definition_sync(ctx: &HandlerContext<'_>) -> Result<(), GatewayError> {
    if let Some(app) = ctx.application_instance_uuid {
        let notice = wire::version_notice(ctx.sde.achievements.checkpoint_metadata().version, app).map_err(GatewayError::Internal)?;
        ctx.world.notice_hub().dispatch(notice, |id| ctx.world.online_session(id));
    }
    Ok(())
}
