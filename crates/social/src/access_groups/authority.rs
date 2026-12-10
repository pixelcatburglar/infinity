//! Access-group authority and live affiliation resolution for ownerGroupManager.
//! Uses canonical groups and current active character/corporation authority, including
//! effective title roles. No affiliation or corporation roster cache grants access.
use infinity_core::messages;
use {infinity_storage::{dao, Executor}}; use infinity_service::call::{notify_error, CallError};
use super::{ADMIN, EXCLUDED, MEMBER, NONE, PUBLIC};

pub async fn membership(ex: &(impl Executor + ?Sized), character: i64, group: i64) -> Result<i32, CallError> {
    let row = dao::access_groups::group(ex, group).await?
        .ok_or_else(|| notify_error(messages::access_groups::MISSING))?;
    let Some(current) = infinity_service::corporation::load(ex, character).await? else { return Ok(NONE); };
    let corp = current.corporation;
    if dao::access_groups::corporations::owned(&row) {
        if !current.live || corp != row.creator_id { return Ok(NONE); }
        // Server policy: active CEO/effective directors administer the read-only
        // corporation group; the client specifies no separate manager mapping.
        return Ok(if infinity_service::corporation::allows(&current, corp, infinity_core::consts::ROLE_DIRECTOR) { ADMIN } else { MEMBER });
    }
    let alliance = dao::alliances::live_corporation_alliance(ex, corp).await?.flatten();
    let mut entities = vec![character, corp];
    if let Some(id) = alliance { entities.push(id); }
    entities.push(PUBLIC);
    let rows = dao::access_groups::matching_members(ex, group, &entities).await?;
    if rows.iter().any(|r| r.membership_type == EXCLUDED) { return Ok(EXCLUDED); }
    for id in entities {
        if let Some(row) = rows.iter().find(|r| r.member_id == id) {
            return Ok(if id == character { row.membership_type } else if (MEMBER..=ADMIN).contains(&row.membership_type) { MEMBER } else { NONE });
        }
    }
    Ok(NONE)
}
