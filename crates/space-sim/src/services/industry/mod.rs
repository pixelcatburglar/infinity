//! Industry jobs at NPC stations: manufacturing, research, copying and invention
//! (`industryManager`, `facilityManager`, `industryMonitor`; eve/client/script/industry and
//! the client's industry package, which works out the same numbers to preview a job).
//!
//! Stations with a factory (station service 14) manufacture; stations with a laboratory (15)
//! research, copy and invent. Jobs use the owner's selected authorized custody locations
//! and a separately authorized personal or corporation wallet.
//! The server works out materials, time and cost itself, as the industry package does:
//! materials from the blueprint's ME, time from its TE and the character's industry
//! attributes (services::fit), and cost from the estimated item value (adjusted prices) times
//! the system cost index plus the facility tax, the SCC surcharge and, in high-sec, the
//! security tax. These rates, invention skill probability, run limits and completed-job history
//! are operator policies in the industry configuration. Blueprint and station-operation data
//! comes from the immutable typed SDE.
//! NPC facility tax settings are read-only; submitted cost and tax quotes are checked against
//! the same configured tax and system index used for settlement.
//! Deadlines in game.jobs persist readiness across restarts; delivery remains explicit.
//! Structures and reactions are not supported.
//! Legacy jobs whose blueprint was already missing or moved before custody prevention
//! are refused at delivery and may require operator repair.

use infinity_economy::industry::{authorization, facility, Facility, job, job_keyval, mechanics::job_counts};
use infinity_storage::dao::industry as industry_dao;
use infinity_economy::market::lock;
use super::rand01;
use infinity_service::call::{db_err, notify_error, user_error, value_id_list, Call, CallError, CallResult};
use crate::client::Client;
use crate::db::outbox::{dispatch_client, Outbox};
use infinity_core::messages;
use infinity_sde::industry::{MANUFACTURING, RESEARCH_TIME, RESEARCH_MATERIAL, COPYING, INVENTION};
use marshal::Value;
use std::sync::Arc;
use tracing::info;
mod runtime;
pub mod completion;
mod facility_manager;
mod industry_manager;
mod industry_monitor;
mod mechanics;
use mechanics::{complete, install};
#[cfg(all(test, feature = "tests-economy"))]
#[path = "authorization/tests.rs"]
mod authorization_tests;

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "facilityManager" => facility_manager::dispatch(c, call).await,
        "industryManager" => industry_manager::dispatch(c, call).await,
        "industryMonitor" => industry_monitor::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-economy"))]
mod tests;

