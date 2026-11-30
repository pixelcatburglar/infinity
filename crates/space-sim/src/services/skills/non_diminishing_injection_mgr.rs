//! Non-diminishing injector credit read for the client cache.
//! eve/client/script/ui/services/nonDiminishingInjectionService.py:27-50 caches
//! the scalar and updates it from added, used and removed notifications.
//! Uses active game.items and game.item_attributes with SDE type defaults.
//! With no selected character the credit count is zero without a database read.
//! Native booster charge policy beyond persisted active uses is not modelled.
use infinity_service::call::{Call, CallResult};
use crate::{client::Client, db::outbox::Outbox};
use marshal::Value;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if (call.service, call.method) != ("nonDiminishingInjectionMgr", "GetAvailableNonDiminishingInjections") { return None; }
    let character = if matches!(c.session.get("charid"), Value::None) { None } else { Some(c.session.int("charid").unwrap_or(0)) };
    Some(infinity_social::skills::trading::current_credits::<_, Outbox>(&c.db, &c.sde, character).await)
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
