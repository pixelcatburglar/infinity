//! Live home-clone medical orchestration for home_station.self_destruct_clone.
//! The host validates the selected online body and applies its committed session
//! change; station lookup and home resolution live in infinity-social.
use super::*;
use infinity_service::call::notify_error;
pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if (call.service, call.method) != ("home_station", "self_destruct_clone") { return None; }
    Some(async {
        if call.bound || !call.args.is_empty()
            || !(matches!(call.kwargs, Value::None)
                || matches!(call.kwargs, Value::Dict(entries) if entries.is_empty())) {
            return Err(notify_error(infinity_core::messages::clones::SELF_DESTRUCT_INVALID_ARGUMENTS));
        }
        let identity = infinity_service::identity::Identity::from_session(&c.session);
        let expected = infinity_core::session::OnlineSession::from_session(&c.session)
            .filter(|expected| expected.user_id == Some(c.login.user_id))
            .ok_or_else(|| notify_error(infinity_core::messages::clones::STALE_BODY))?;
        let (db, world, sde) = (c.db.clone(), c.world.clone(), c.sde.clone());
        crate::services::ship::loss::medical::self_destruct(
            &identity, &expected, &db, &world, &sde,
            move |change: crate::services::ship::SessionChange,
                  outbox: crate::db::outbox::Outbox<crate::services::effects::online::OnlineChanged>| {
                c.change_session(change.updates);
                crate::services::effects::online::dispatch_changed((), outbox, c)
            },
        ).await?;
        Ok(Value::None)
    }.await)
}
#[cfg(all(test, feature = "tests-services"))] mod tests;
