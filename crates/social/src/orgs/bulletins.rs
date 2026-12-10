//! Organization bulletin rows, optimistic edits and owner-local ordering.
//! Mirrors base_corporation.GetBulletins/UpdateBulletin using game.org_bulletins.
//! Caller holds the organization admission lock; no RPC or timer is owned here.
use infinity_storage::{dao::orgs, Executor};
use infinity_service::{call::{db_err, user_error, CallResult}, values::crowset};
use infinity_core::{messages, time::filetime_now};
use marshal::{DbRowDescriptor, DbType, Value};
pub async fn read(ex: &(impl Executor + ?Sized), owner: i64) -> CallResult {
    let header = DbRowDescriptor::new([("bulletinID", DbType::I4), ("ownerID", DbType::I4), ("title", DbType::WStr), ("body", DbType::WStr), ("editCharacterID", DbType::I4), ("editDateTime", DbType::FileTime), ("sortOrder", DbType::I4)]);
    let rows = orgs::bulletins(ex, owner).await.map_err(db_err)?.into_iter().map(|r| header.row(&[Value::Int(r.id), Value::Int(owner), Value::unicode(r.title), Value::unicode(r.body), Value::Int(r.edit_char_id), Value::Int(r.edit_date), Value::Int(i64::from(r.sort_order))])).collect();
    Ok(crowset(&header, rows))
}
pub async fn save(ex: &(impl Executor + ?Sized), actor: i64, owner: i64, title: &str, body: &str, edit: Option<(i64, i64)>) -> CallResult {
    let now = filetime_now();
    if let Some((id, seen)) = edit {
        if orgs::update_bulletin(ex, id, owner, seen, title, body, actor, now.max(seen.saturating_add(1))).await.map_err(db_err)? == 0 {
            let message = if orgs::edit_date(ex, id, owner).await.map_err(db_err)?.is_some() { messages::MSG_CORP_BULLETIN_HAS_BEEN_EDITED } else { messages::MSG_CORP_BULLETIN_NOT_FOUND };
            return Err(user_error(message, vec![]));
        }
    } else {
        if orgs::bulletin_count(ex, owner).await.map_err(db_err)? >= infinity_config::game().corporations.max_bulletins { return Err(user_error(messages::MSG_CORP_TOO_MANY_BULLETINS, vec![])); }
        orgs::insert_bulletin(ex, owner, title, body, actor, now).await.map_err(db_err)?;
    }
    Ok(Value::None)
}
pub async fn delete(ex: &(impl Executor + ?Sized), owner: i64, id: i64) -> CallResult {
    if orgs::delete_bulletin(ex, id, owner).await.map_err(db_err)? == 0 { return Err(user_error(messages::MSG_CORP_BULLETIN_NOT_FOUND, vec![])); }
    Ok(Value::None)
}
pub async fn order(ex: &(impl Executor + ?Sized), actor: i64, owner: i64, ids: &[i64]) -> CallResult {
    let rows = orgs::bulletins(ex, owner).await.map_err(db_err)?;
    let mut unique = ids.to_vec(); unique.sort_unstable(); unique.dedup();
    if unique.len() != ids.len() || ids.iter().any(|id| !rows.iter().any(|r| r.id == *id)) { return Err(user_error(messages::MSG_CORP_BULLETIN_NOT_FOUND, vec![])); }
    for (position, id) in ids.iter().enumerate() {
        let row = rows.iter().find(|r| r.id == *id).ok_or_else(|| user_error(messages::MSG_CORP_BULLETIN_NOT_FOUND, vec![]))?;
        if !orgs::order_bulletin(ex, owner, *id, row.edit_date, position as i32, actor, filetime_now().max(row.edit_date.saturating_add(1))).await.map_err(db_err)? { return Err(user_error(messages::MSG_CORP_BULLETIN_HAS_BEEN_EDITED, vec![])); }
    }
    Ok(Value::None)
}
