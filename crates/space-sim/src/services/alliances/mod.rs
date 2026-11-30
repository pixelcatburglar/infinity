//! Alliance transport and live sovereignty/law adapters.
//! Closed governance, membership, wire projections and billing policy live in infinity-social.
//! World admission and publication retain the original transaction and notification ordering.
use infinity_social::alliances::APP_REJECTED;
use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult};
use infinity_service::corporation::membership;
use infinity_storage::dao::alliances as dao;
use infinity_core::messages;
use crate::{client::Client, db::{Db, outbox::{Outbox, dispatch_world}}, space::World};
use marshal::Value;
pub(crate) mod alliance_registry;
pub(crate) mod admission;
pub(crate) mod policy;
pub(crate) mod billing;
mod runtime;
/// The alliance a bound allianceRegistry is for (bindParams `(allianceID, isMaster)`).
fn bound_alliance(c: &Client, call: &Call<'_>) -> Option<i64> {
    call.bind_params
        .and_then(|p| p.as_int().or_else(|| p.items().and_then(|t| t.first()?.as_int())))
        .or_else(|| c.session.int("allianceid"))
}



// ---------------------------------------------------------------- calls

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "allianceRegistry" => alliance_registry::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-social"))]
mod tests;
