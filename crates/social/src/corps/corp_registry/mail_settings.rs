//! Current-member corporation mail settings, sharing the send path's admission lock.
//! Mirrors corp_ui_home.RestrictCorpMailsEntry against game.corporations.
//! No setting-change notification exists in the client; reopening reads durable state.
use infinity_service::{call::{CallError, CallResult, db_err, notify_error}, corporation as permissions};
use infinity_storage::{dao::corporations::{registry, settings}, transaction::TransactionContext};
use infinity_core::{consts::ROLE_DIRECTOR, messages};
use marshal::Value;
pub async fn setting<C: TransactionContext<()>>(db: &C, actor: i64, corporation: i64, restricted: Option<bool>) -> CallResult {
    let denied = || notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION);
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        if !registry::lock_admission(tx, &[], &[corporation], &[actor]).await.map_err(db_err)? { return Err(denied()); }
        let authority = permissions::load(tx, actor).await?.filter(|a| a.live && a.corporation == corporation).ok_or_else(denied)?;
        let current = settings::mail_restriction(tx, corporation).await.map_err(db_err)?.ok_or_else(denied)?;
        if let Some(restricted) = restricted {
            if !permissions::is_player_corp(corporation) || !permissions::allows(&authority, corporation, ROLE_DIRECTOR) { return Err(denied()); }
            if !settings::set_mail_restriction(tx, corporation, restricted).await.map_err(db_err)? { return Err(denied()); }
            Ok(Value::None)
        } else { Ok(Value::Bool(current)) }
    }), |value, ()| std::future::ready(Ok::<_, CallError>(value))).await
}
