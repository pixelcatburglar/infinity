//! Category score and reached milestones for CategoryStateAttributes.from_proto.
//! Uses the service's durable score projection and immutable category catalogue;
//! this query never changes caller identity or grants rewards.
use prost_reflect::DynamicMessage;
use super::{wire, error, bad};
use super::super::{context::HandlerContext, error::GatewayError, message::response_for};
use crate::services::achievements::queries;

pub(super) async fn handle(ctx: &HandlerContext<'_>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let character = ctx.require_character()?.char_id;
    let id = wire::uuid(request, "category").ok_or_else(bad)?;
    let state = queries::get_category(ctx.db, ctx.sde, character, id).await.map_err(error)?;
    let mut response = response_for(name).map_err(GatewayError::Internal)?;
    wire::category_state(&mut response, &state).map_err(GatewayError::Internal)?;
    Ok(response)
}
