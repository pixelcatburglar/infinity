//! GM-only mute overlay for chat/client/chat_service.py. Independent records in
//! game.chat_gm_mutes and durable game.jobs never modify ordinary room ACLs.
//! Persistent player/private rooms and active non-local system rooms are supported;
//! local rooms and unknown room identities are refused.
use std::sync::Arc;
use infinity_core::{consts::{GM_ROLES, FILETIME_SECOND}, messages::chat as text, session::OnlineSession, time::{filetime_now, filetime_ticks_from_seconds}};
use infinity_service::call::{CallError, notify_error};
use infinity_storage::{dao::{chat_channels, chat_gm_mutes, characters::lookup}, Executor};
use crate::{chat::Hub, client::Client, db::{Db, outbox::Outbox}};
use super::{authority, expiry};

pub(crate) fn require_gm(c: &Client) -> Result<i64, CallError> {
    if c.login.role & GM_ROLES == 0 { return Err(notify_error(text::FORBIDDEN)); }
    OnlineSession::from_session(&c.session).map(|s| s.character_id).filter(|id| *id > 0)
        .ok_or_else(|| notify_error(text::FORBIDDEN))
}

async fn validate(ex: &(impl Executor + ?Sized), name: &str, target: i64, system_room: bool) -> Result<(), CallError> {
    if target <= 0 || lookup::find(ex, "", Some(target)).await? != Some(target) { return Err(notify_error(text::INVALID)); }
    if name.is_empty() || name.contains('\0') { return Err(notify_error(text::INVALID)); }
    if let Some(room) = chat_channels::get_for_update(ex, name).await? {
        if authority::valid_room(&room) { return Ok(()); }
    } else if system_room { return Ok(()); }
    Err(notify_error(text::INVALID))
}

pub(crate) async fn mute(db: &Db, hub: &Hub, actor: i64, name: &str, target: i64, reason: &str, duration: i64) -> Result<(), CallError> {
    if duration <= 0 || duration > i64::MAX / FILETIME_SECOND || reason.contains('\0') { return Err(notify_error(text::INVALID)); }
    let expires_at = filetime_now().checked_add(filetime_ticks_from_seconds(duration)).ok_or_else(|| notify_error(text::INVALID))?;
    let system_room = hub.active_system_room(name);
    let name: Arc<str> = Arc::from(name);
    let reason: Arc<str> = Arc::from(reason);
    db.transaction(|tx, outbox: &mut Outbox<authority::ChatEffect>| {
        let name = Arc::clone(&name); let reason = Arc::clone(&reason);
        Box::pin(async move {
            validate(tx, &name, target, system_room).await?;
            chat_gm_mutes::upsert(tx, &name, target, expires_at, actor, &reason).await?;
            expiry::schedule_gm(tx, &name, target, expires_at).await?;
            outbox.operation(authority::ChatEffect::Refresh(name.to_string()));
            Ok(())
        })
    }, |value, outbox| async move { crate::scheduler::wake(); authority::dispatch(value, outbox, hub).await }).await
}

pub(crate) async fn unmute(db: &Db, hub: &Hub, name: &str, target: i64) -> Result<(), CallError> {
    let system_room = hub.active_system_room(name);
    let name: Arc<str> = Arc::from(name);
    db.transaction(|tx, outbox: &mut Outbox<authority::ChatEffect>| {
        let name = Arc::clone(&name);
        Box::pin(async move {
            validate(tx, &name, target, system_room).await?;
            chat_gm_mutes::remove(tx, &name, target).await?;
            expiry::cancel_gm(tx, &name, target).await?;
            outbox.operation(authority::ChatEffect::Refresh(name.to_string()));
            Ok(())
        })
    }, |value, outbox| authority::dispatch(value, outbox, hub)).await
}

#[cfg(all(test, feature = "tests-runtime"))]
pub(crate) mod capture;
