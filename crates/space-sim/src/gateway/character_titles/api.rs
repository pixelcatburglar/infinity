//! Player title queries and equipment for TitleRequestMessenger.
//! Ownership/equipment use the durable DAO; definitions come from Sde.
//! Public target character is never substituted into the authenticated identity.
use prost_reflect::{DynamicMessage, ReflectMessage, Value as PV};
use infinity_storage::dao::{character_titles as dao, characters::persistence};
use infinity_content::{character_titles::TitleId, uuid_text::{self, Case}};
use super::{wire, error};
use super::super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::{child, msg_field, response_for, set, str_field}};
use crate::services::character_titles::{self, Change};

/// request_messenger.py:get_owned_titles_request asks for 100 entries.
const DEFAULT_PAGE_SIZE: u32 = 100;
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor { character: i64, version: u8, after: String }
fn bad() -> GatewayError { GatewayError::refusal(FailureCode::BadRequest) }
fn cursor(text: &str, character: i64) -> Result<Option<TitleId>, GatewayError> {
    if text.is_empty() { return Ok(None); }
    let cursor: Cursor = serde_json::from_str(text).map_err(|_| bad())?;
    if cursor.character != character || cursor.version != 1 { return Err(bad()); }
    Ok(Some(uuid_text::parse(&cursor.after, Case::Lowercase).ok_or_else(bad)?))
}
pub(in crate::gateway) async fn handle(ctx: &HandlerContext<'_>, name: &str, req: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let mut response = response_for(name).map_err(GatewayError::Internal)?;
    match name.rsplit('.').next().unwrap_or_default() {
        "GetEquippedForCharacterRequest" => {
            ctx.require_user()?;
            let character = msg_field(req, "character").and_then(|m| m.get_field_by_name("sequential").and_then(|v| v.as_u32())).filter(|id| *id > 0).ok_or_else(bad)?;
            let character = i64::from(character);
            if persistence::user_for_character(ctx.db, character).await?.is_none() { return Err(GatewayError::refusal(FailureCode::NotFound)); }
            // Register before reading so a committed change cannot fall in the
            // gap between reading a cached value and establishing interest.
            if let Some(app) = ctx.application_instance_uuid { ctx.world.notice_hub().watch_title(app, character); }
            let title = dao::equipped(ctx.db, character).await?;
            wire::equipped(&mut response, title.as_deref()).map_err(GatewayError::Internal)?;
        }
        "GetOwnedRequest" => {
            let character = ctx.require_character()?.char_id;
            let page = msg_field(req, "page");
            let size = page.as_ref().and_then(|p| p.get_field_by_name("size").and_then(|v| v.as_u32())).filter(|n| *n != 0).unwrap_or(DEFAULT_PAGE_SIZE);
            let after = cursor(&page.as_ref().map(|p| str_field(p, "token")).unwrap_or_default(), character)?;
            let mut rows = dao::owned(ctx.db, character, after.as_ref().map(|id| id.as_slice()), i64::from(size) + 1).await?;
            let more = rows.len() > size as usize;
            rows.truncate(size as usize);
            let mut titles = Vec::with_capacity(rows.len());
            for row in &rows {
                let title = wire::title_value(&response.descriptor(), "titles", &row.title_id).map_err(GatewayError::Internal)?;
                titles.push(PV::Message(title));
            }
            set(&mut response, "titles", PV::List(titles)).map_err(GatewayError::Internal)?;
            let token = if more {
                let id: TitleId = rows.last().ok_or_else(bad)?.title_id.as_slice().try_into().map_err(|_| bad())?;
                serde_json::to_string(&Cursor { character, version: 1, after: uuid_text::format(&id) }).map_err(|e| GatewayError::Internal(e.into()))?
            } else { String::new() };
            let mut next = child(&response.descriptor(), "next_page").map_err(GatewayError::Internal)?;
            set(&mut next, "token", PV::String(token)).map_err(GatewayError::Internal)?;
            set(&mut response, "next_page", PV::Message(next)).map_err(GatewayError::Internal)?;
            if let Some(app) = ctx.application_instance_uuid {
                let notice = wire::version_notice(ctx.sde.character_titles.checkpoint_metadata().version, app).map_err(GatewayError::Internal)?;
                ctx.world.notice_hub().dispatch(notice, |id| ctx.world.online_session(id));
            }
        }
        method @ ("EquipRequest" | "UnequipRequest") => {
            let character = ctx.require_character()?.char_id;
            let user = ctx.require_user()?;
            let change = if method == "EquipRequest" { Change::Equip(wire::title(req, "title").ok_or_else(bad)?) } else { Change::Unequip };
            character_titles::change(ctx.db, ctx.world, character, user, change).await.map_err(error)?;
        }
        _ => return Err(bad()),
    }
    Ok(response)
}
