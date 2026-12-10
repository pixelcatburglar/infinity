//! Unclaimed milestone pages and atomic reward claims for the reward messenger.
//! Reads durable entitlements/claims. Only Claim adapts the client's category-row
//! achievement source; achievement Get remains achievement-only.
use prost_reflect::{DynamicMessage, ReflectMessage, Value as PV};
use crate::services::achievements::{queries, rewards, RewardSource};
use super::{wire, error, bad};
use super::super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::{child, msg_field, response_for, set, str_field}};

/// AchievementRequestMessenger requests pages of 100 milestone groups.
const DEFAULT_PAGE_SIZE: u32 = 100;
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor { character: i64, version: u8, after: RewardSource }
fn cursor(text: &str, character: i64) -> Result<Option<RewardSource>, GatewayError> {
    if text.is_empty() { return Ok(None); }
    let value: Cursor = serde_json::from_str(text).map_err(|_| bad())?;
    if value.character != character || value.version != 1 { return Err(bad()); }
    Ok(Some(value.after))
}
fn source(ctx: &HandlerContext<'_>, request: &DynamicMessage) -> Result<RewardSource, GatewayError> {
    if request.has_field_by_name("achievement_source") {
        let source = msg_field(request, "achievement_source").ok_or_else(bad)?;
        let achievement = wire::uuid(&source, "achievement").ok_or_else(bad)?;
        let milestone = wire::uuid(&source, "milestone").ok_or_else(bad)?;
        if let Some(category) = ctx.sde.achievements.category(&achievement) {
            if !category.milestones.iter().any(|value| value.id == milestone) {
                return Err(GatewayError::refusal(FailureCode::NotFound));
            }
            return Ok(RewardSource::Category { category: achievement, milestone });
        }
        Ok(RewardSource::Achievement { achievement, milestone })
    } else if request.has_field_by_name("category_source") {
        let source = msg_field(request, "category_source").ok_or_else(bad)?;
        Ok(RewardSource::Category {
            category: wire::uuid(&source, "category").ok_or_else(bad)?,
            milestone: wire::uuid(&source, "milestone").ok_or_else(bad)?,
        })
    } else { Err(bad()) }
}
pub(super) async fn handle(ctx: &HandlerContext<'_>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let identity = ctx.require_character()?;
    let mut response = response_for(name).map_err(GatewayError::Internal)?;
    match name.rsplit('.').next().unwrap_or_default() {
        "ClaimRequest" => rewards::claim(ctx.db, ctx.world, identity, source(ctx, request)?).await.map_err(error)?,
        "GetUnclaimedRequest" => {
            let page = msg_field(request, "page");
            let size = page.as_ref().and_then(|page| page.get_field_by_name("size").and_then(|value| value.as_u32()))
                .filter(|size| *size != 0).unwrap_or(DEFAULT_PAGE_SIZE);
            let after = cursor(&page.as_ref().map(|page| str_field(page, "token")).unwrap_or_default(), identity.char_id)?;
            let mut rows = queries::get_unclaimed(ctx.db, identity.char_id, after.as_ref(), i64::from(size) + 1).await.map_err(error)?;
            let more = rows.len() > size as usize;
            rows.truncate(size as usize);
            let values = rows.iter().map(|row| wire::unclaimed(&response, row).map(PV::Message)).collect::<anyhow::Result<Vec<_>>>().map_err(GatewayError::Internal)?;
            set(&mut response, "rewards", PV::List(values)).map_err(GatewayError::Internal)?;
            let token = if more {
                let after = rows.last().ok_or_else(bad)?.source;
                serde_json::to_string(&Cursor { character: identity.char_id, version: 1, after }).map_err(|error| GatewayError::Internal(error.into()))?
            } else { String::new() };
            let mut next = child(&response.descriptor(), "next_page").map_err(GatewayError::Internal)?;
            set(&mut next, "token", PV::String(token)).map_err(GatewayError::Internal)?;
            set(&mut response, "next_page", PV::Message(next)).map_err(GatewayError::Internal)?;
            super::achievement::definition_sync(ctx)?;
        }
        _ => return Err(bad()),
    }
    Ok(response)
}
