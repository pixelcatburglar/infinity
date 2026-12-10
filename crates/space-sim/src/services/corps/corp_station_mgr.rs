//! Thin bound ordinary-station headquarters RPC adapter.
//! The social corporation owner performs current docking, authority and transaction rules.
use super::*;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if (call.service, call.method) != ("corpStationMgr", "MoveCorpHQHere") { return None; }
    if !call.bound || !call.args.is_empty() { return Some(Err(notify_error(messages::headquarters::INVALID_LOCATION))); }
    let Some(station) = call.bind_params.and_then(|value| value.as_int().or_else(|| value.items()?.first()?.as_int())) else {
        return Some(Err(notify_error(messages::headquarters::INVALID_LOCATION)));
    };
    Some(infinity_social::corps::corp_station_mgr::move_here(&c.db, &c.sde, infinity_service::identity::Identity::from_session(&c.session), station,
        |value, outbox: Outbox| dispatch_world(value, outbox, &c.world)).await)
}
