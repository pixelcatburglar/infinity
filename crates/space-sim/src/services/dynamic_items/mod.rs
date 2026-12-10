//! Dynamic-item RPC routing and shared atomic inventory mechanics for
//! `eve/client/script/dogma/dynamicItemSvc.py`. Static rules come from startup SDE;
//! provenance and raw factors are persisted with dynamic-owned bases. Fusion,
//! disabled renewal and same-identity erasure share custody and notification policy.
//! Fitted and deployed inputs requiring World removal are refused.
mod dynamic_item_service;
mod mutation;
pub(super) mod effective;
mod fusion;
mod renewal;
mod erasure;
pub(in crate::services) mod shared;

use crate::client::Client;
use infinity_service::call::{Call, CallResult};

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "dynamicItemService" { return None; }
    dynamic_item_service::dispatch(c, call).await
}

#[cfg(all(test, feature = "tests-effects"))]
mod tests;
