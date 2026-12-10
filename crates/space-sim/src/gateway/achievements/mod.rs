//! Achievement progress, category scores, reward claims and administration.
//! Mirrors AchievementRequestMessenger and AchievementNoticeListener. Definitions
//! come from the immutable ACHV catalogue; durable state and reward delivery live
//! in services::achievements. Local pinning/tracking remains client settings.
pub(super) mod definition;
mod achievement;
mod category;
mod showcase;
mod reward;
mod admin;
pub(crate) mod wire;

use prost_reflect::DynamicMessage;
use super::{context::HandlerContext, error::{FailureCode, GatewayError}};

fn error(error: crate::services::achievements::Error) -> GatewayError {
    use crate::services::achievements::Error;
    match error {
        Error::BadRequest => GatewayError::refusal(FailureCode::BadRequest),
        Error::Forbidden => GatewayError::refusal(FailureCode::Forbidden),
        Error::NotFound => GatewayError::refusal(FailureCode::NotFound),
        Error::Conflict => GatewayError::refusal(FailureCode::Conflict),
        Error::AlreadyClaimed => GatewayError::refusal(FailureCode::Gone),
        Error::Database(error) => GatewayError::Database(error),
        Error::Internal(error) => GatewayError::Internal(error),
    }
}
fn bad() -> GatewayError { GatewayError::refusal(FailureCode::BadRequest) }

pub(in crate::gateway) async fn handle(ctx: &HandlerContext<'_>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    match name {
        "eve_public.achievement.api.GetRequest" => achievement::handle(ctx, name, request).await,
        "eve_public.achievement.category.api.GetRequest" => category::handle(ctx, name, request).await,
        "eve_public.achievement.showcase.api.GetCharacterScoreRequest" => showcase::handle(ctx, name, request).await,
        "eve_public.achievement.reward.api.GetUnclaimedRequest" | "eve_public.achievement.reward.api.ClaimRequest" => reward::handle(ctx, name, request).await,
        "eve_public.achievement.api.admin.ResetAllRequest" | "eve_public.achievement.api.admin.AddProgressRequest" |
        "eve_public.achievement.api.admin.CompleteRequest" | "eve_public.achievement.api.admin.ResetRequest" => admin::handle(ctx, name, request).await,
        _ => Err(bad()),
    }
}

#[cfg(all(test, feature = "tests-gateway"))] mod tests;
