//! Persisted character jump-drive deadlines consumed by crimewatchTimers.py.
//! Reads game.characters; expiry is lazy and never writes on a timer tick.
use super::*;
use infinity_storage::dao::characters::jump_timers;


pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.method {
        "GetTimers" => Some(async {
            let character = c.session.int("charid").ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::MUST_BE_IN_SPACE))?;
            if !(call.args.is_empty() || matches!(call.args, [Value::Int(id)] if *id == character)) {
                return Err(infinity_service::call::notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID));
            }
            let timers = jump_timers::get(&c.db, character).await.map_err(infinity_service::call::db_err)?
                .ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID))?;
            Ok(crate::services::ship::jump_drive::timer_values(timers))
        }.await),
        _ => None,
    }
}
