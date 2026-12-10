//! Public character score for get_achievement_score_request.
//! Reads durable service scores under a user identity; the requested character
//! is a public query target, never an authenticated caller replacement.
use prost_reflect::{DynamicMessage, Value as PV};
use super::{error, bad};
use super::super::{context::HandlerContext, error::GatewayError, message::{msg_field, response_for, set}};
use crate::services::achievements::queries;

pub(super) async fn handle(ctx: &HandlerContext<'_>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    ctx.require_user()?;
    let character = msg_field(request, "character")
        .and_then(|id| id.get_field_by_name("sequential").and_then(|value| value.as_u32()))
        .filter(|id| *id > 0).ok_or_else(bad)?;
    let score = queries::get_character_score(ctx.db, i64::from(character)).await.map_err(error)?;
    let mut response = response_for(name).map_err(GatewayError::Internal)?;
    set(&mut response, "score", PV::U32(score)).map_err(GatewayError::Internal)?;
    Ok(response)
}
