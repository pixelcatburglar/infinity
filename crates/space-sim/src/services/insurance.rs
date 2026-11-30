//! Insurance RPC identity capture and committed notification dispatch.
//! Issuance, replacement, cancellation, query and payout policy live in infinity_economy.
use crate::{client::Client, db::outbox::{Outbox, dispatch_world}};
use infinity_service::call::{Call, CallResult};

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "insuranceSvc" { return None; }
    let world = &*c.world;
    infinity_economy::insurance::dispatch::<_, Outbox, _, _>(
        &c.db, &c.sde, c.session.int("charid").unwrap_or(0), call,
        |value, outbox| std::future::ready(dispatch_world(value, outbox, world)),
    ).await
}

#[cfg(all(test, feature = "tests-economy"))]
mod tests;
