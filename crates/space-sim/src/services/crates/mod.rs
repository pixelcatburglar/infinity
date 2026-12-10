//! Crate service routing for eve/client/script/ui/crate/controller.py and
//! recruitment_crate_controller.py. Previews use the startup SDE catalogue,
//! composed from native crate data and server-authored content, and instance
//! previews share source refusals and authenticated inventory access.
//!
//! Destination queries apply the same authorization and eligibility checks as
//! opening, without reserving anything; opening checks the current state again.
//! Authorized, reachable direct-list crates and complete docked native choice
//! crates open transactionally. Quantities, canonical reward bindings and durable
//! `game.crate_openings` request receipts commit together. A replay returns the
//! original rows without loading the source or notifying again. Internal calls
//! without transport request identity retain one execution per call.
//! `game.crate_rewards` supports optional `ClaimLoot` acknowledgement; rewards
//! already exist when opening returns. Authored special entitlements survive the
//! source crate and are consumed atomically with fitted assets or non-downgrading skills.

mod catalogue;
mod crate_service;
mod opening;
mod runtime;
mod special;

use crate::client::Client;
use infinity_service::call::{Call, CallResult};
use infinity_economy::crates::invalid_source;

pub(crate) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "crateService" => crate_service::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-economy"))] mod tests;
