//! `corpRegistry.SetCorpWelcomeMail`: authority-gated corporation welcome-mail mutation.
//! Client `eve/client/script/ui/services/corporation`; persists the body in `game.corporations`
//! and notifies active members. The shared mail delivery validates the title/body content.
use infinity_core::time::{filetime_now};
use super::*;

/// Store the client-supplied welcome body and invalidate current members' caches after commit.
pub async fn set<C, O, D>(db: &C, call: &Call<'_>, corp: i64, me: i64, dispatch: D) -> CallResult
where C: TransactionContext<O>, O: Default + Notifications, D: FnOnce(Value, O) -> CallResult + Send {
    let [Value::Unicode(text)] = call.args else {
        return Err(notify_error(messages::mail::INVALID_ARGUMENT));
    };
    crate::mail::delivery::validate_content(messages::corps::WELCOME_MAIL_TITLE, text)?;
    let now = filetime_now();
    db.transaction(
        |tx, outbox: &mut O| {
            let text = text.clone();
            Box::pin(async move {
                if !registry::lock_admission(tx, &[], &[corp], &[me]).await.map_err(db_err)? {
                    return Err(notify_error(messages::corps::WELCOME_MAIL_AUTHORITY_REQUIRED));
                }
                if !permissions::has(tx, me, corp, ROLE_DIRECTOR | ROLE_PERSONNEL_MANAGER).await?
                    || dispatch_dao::set_welcome_mail(tx, corp, &text).await.map_err(db_err)? != 1 {
                    return Err(notify_error(messages::corps::WELCOME_MAIL_AUTHORITY_REQUIRED));
                }
                for member in infinity_storage::dao::characters::members::active_ids(tx, corp).await.map_err(db_err)? {
                    outbox.notify_pilot(member, "OnCorporationWelcomeMailChanged", vec![Value::Int(me), Value::Int(now)]);
                }
                Ok(Value::None)
            })
        },
        |value, outbox| std::future::ready(dispatch(value, outbox)),
    ).await
}
