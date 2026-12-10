//! Corporation transport and live runtime adapters for corpRegistry and voting.
//! Closed registry, membership, role, governance and ledger rules live in infinity-social,
//! using game corporation rows and the shared corporation authority. This module retains
//! only the real World/law/sovereignty/custody publication and scheduler entry points.
//! It mirrors eve/client/script/ui/services/corporation; unsupported corporation owner
//! ranges and racial restrictions remain documented with the lower business owner.

use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult};
use crate::client::Client;
use infinity_core::time::filetime_now;
use infinity_storage::dao::corporations::registry;
use crate::db::Db;
use crate::db::outbox::{dispatch_world, Outbox};
use infinity_core::messages;
use infinity_sde::Sde;
use crate::space::World;
use marshal::Value;
use std::sync::Arc;
use tracing::info;
use infinity_service::corporation::membership;


/// Migrate legacy folded masks exactly once before serving corporation operations.
pub async fn initialize(db: &Db, sde: &Sde) -> Result<(), CallError> {
    infinity_social::corps::initialization::initialize(db, sde, crate::scheduler::wake).await?;
    vote_close::seed(db).await?;
    sanctions::seed(db).await?;
    Ok(())
}





pub(crate) mod corp_registry;
mod runtime;
pub(crate) mod exit;
pub(crate) mod pending_kicks;
#[cfg(all(test, feature = "tests-social"))]
#[path = "tax/tests.rs"]
mod tax_tests;
pub(crate) mod shares;
mod dividends;
pub(crate) mod votes;
mod vote_request;
pub(crate) mod vote_close;
pub(crate) mod sanctions;
pub(crate) mod item_locking;
pub(crate) mod alliance_corp_registry;
mod roles;
mod corp_station_mgr;
use roles::resign_ceo;

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if let Some(result) = corp_station_mgr::dispatch(c, call).await { return Some(result); }
    if let Some(result) = infinity_social::corps::corp_rec_proxy::dispatch(&c.db, &c.session, call,
        |value, outbox: Outbox| dispatch_world(value, outbox, &c.world)).await { return Some(result); }
    if let Some(result) = alliance_corp_registry::dispatch(c, call).await { return Some(result); }
    if let Some(result) = corp_registry::dispatch(c, call).await { return Some(result); }
    if let Some(result) = item_locking::dispatch(c, call).await { return Some(result); }
    votes::dispatch(c, call).await
}

#[cfg(all(test, feature = "tests-social"))] mod tests;
#[cfg(all(test, feature = "tests-social"))]
#[path = "audit/tests.rs"]
mod audit_tests;
