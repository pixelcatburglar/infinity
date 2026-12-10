//! `ship.SelfDestruct(shipID)` and `ship.AbortSelfDestruct(shipID)` boundary.
//! Mirrors menuFunctions.py; only the selected online pilot's in-space hull
//! is admitted. Countdown and wire publication belong to the system actor.
//! No database state or transport ownership is introduced here.
use crate::client::Client;
use infinity_core::{messages::self_destruct as labels, session::OnlineSession};
use infinity_service::call::{Call, CallResult, notify_error};
use marshal::Value;

pub(super) async fn dispatch(client: &mut Client, call: &Call<'_>) -> CallResult {
    let empty_kwargs = matches!(call.kwargs, Value::None)
        || matches!(call.kwargs, Value::Dict(entries) if entries.is_empty());
    let ship = match call.args {
        [Value::Int(ship)] if *ship > 0 && empty_kwargs => *ship,
        _ => return Err(notify_error(labels::INVALID_REQUEST)),
    };
    let expected = OnlineSession::from_session(&client.session)
        .filter(|session| session.station_id.is_none() && session.ship_id == Some(ship)
            && session.system_id.is_some())
        .ok_or_else(|| notify_error(labels::NOT_CURRENT_SHIP))?;
    let binding = client.binding.clone().ok_or_else(|| notify_error(labels::NOT_CURRENT_SHIP))?;
    client.world.self_destruct(binding, expected, call.method == "AbortSelfDestruct").await?;
    Ok(Value::None)
}
