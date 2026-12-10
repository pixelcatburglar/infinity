//! `ship.SafeLogoff` and `ship.AbortSafeLogoff` RPC boundary.
//! Mirrors menuFunctions.py and safeLogoffTimer.py: zero arguments, a list of
//! localization paths on refusal and None on manual abort. Countdown state
//! belongs to the live pilot binding and actor, not a database or Lua timer.
//! Abrupt disconnect remains the existing immediate-departure path.

use crate::client::Client;
use infinity_core::{messages::safe_logoff as labels, session::OnlineSession};
use infinity_service::call::{Call, CallResult, notify_error};
use marshal::Value;

pub(super) async fn dispatch(client: &mut Client, call: &Call<'_>) -> CallResult {
    let empty_kwargs = matches!(call.kwargs, Value::None)
        || matches!(call.kwargs, Value::Dict(entries) if entries.is_empty());
    if !call.args.is_empty() || !empty_kwargs { return Err(notify_error(labels::INVALID_REQUEST)); }
    if call.method == "AbortSafeLogoff" {
        if let Some(binding) = &client.binding {
            binding.abort_safe_logoff(crate::space::safe_logoff::Reason::Manual);
        }
        return Ok(Value::None);
    }
    let expected = OnlineSession::from_session(&client.session)
        .filter(|session| session.station_id.is_none() && session.ship_id.is_some() && session.system_id.is_some())
        .ok_or_else(|| notify_error(labels::NOT_IN_SPACE))?;
    let binding = client.binding.clone().ok_or_else(|| notify_error(labels::NOT_IN_SPACE))?;
    let failed = client.world.start_safe_logoff(binding, expected,
        infinity_config::game().safe_logoff.countdown_seconds).await
        .ok_or_else(|| notify_error(labels::NOT_IN_SPACE))?;
    Ok(crate::space::safe_logoff::label_list(failed))
}
