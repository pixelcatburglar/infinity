//! Current calendar visibility and mutation admission shared by manager and proxy.
//! Mirrors eveCalendarsvc against calendar, character and organization rows; no session role grants.
use super::*;

pub(super) async fn visible(ex: &impl infinity_storage::Executor, event: i64, me: i64, owner: Option<i64>) -> Result<(), CallError> {
    if !dao::visible(ex, event, me, RESPONSE_DELETED).await.map_err(db_err)?
        || match owner { Some(owner) => dao::owner(ex, event).await.map_err(db_err)? != Some(owner), None => false } {
        return Err(notify_error(messages::CALENDAR_EVENT_NOT_FOUND));
    }
    Ok(())
}

pub(super) async fn lock(ex: &impl infinity_storage::Executor, me: i64, owner: i64) -> Result<(), CallError> {
    let (corp, _) = infinity_service::corporation::membership(ex, me).await?;
    let alliances = if owner != me && !infinity_service::corporation::is_player_corp(owner) { vec![owner] } else { vec![] };
    let mut corps = vec![corp];
    if infinity_service::corporation::is_player_corp(owner) { corps.push(owner); }
    if !infinity_storage::dao::corporations::registry::lock_admission(ex, &alliances, &corps, &[me]).await.map_err(db_err)? {
        return Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED));
    }
    Ok(())
}

pub(super) async fn may_manage(ex: &impl infinity_storage::Executor, me: i64, owner: i64) -> Result<bool, CallError> {
    if owner == me { return Ok(true); }
    if infinity_service::corporation::is_player_corp(owner) {
        // Client appConst.corpRoleChatManager; directors inherit it through allows.
        const CHAT_MANAGER: i64 = 36_028_797_018_963_968;
        return infinity_service::corporation::has(ex, me, owner, CHAT_MANAGER).await;
    }
    crate::alliances::executor_director(ex, me, owner).await
}
