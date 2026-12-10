//! Closed character services, using startup SDE, shared identity and storage contracts.
//! Mirrors charMgr, paperDollServer and corporationSvc. Live body, repair and
//! actor coordination remain in the host; durable character business is owned here.
use infinity_service::call::{db_err, Call, CallError, CallResult};
use infinity_service::values::{keyval, rowset};
use infinity_core::consts::{FILETIME_SECOND, FILETIME_UNIX_EPOCH, TYPE_CHARACTER};
use infinity_storage::transaction::TransactionContext;
use marshal::Value;
pub mod creation;
pub mod provisioning;
pub mod npc_control;
pub mod home_station;
mod char_mgr;
mod contacts;
mod contact_labels;
mod paper_doll_server;
mod profile;
mod owner_notes;
pub mod recustomization;
pub mod names;
pub mod rename;
mod corporation_svc;
pub mod repair_runtime;
mod repair_svc;
pub mod runtime;
use runtime::{Context, CharacterRuntime};
fn char_id<C, R: CharacterRuntime>(c: &Context<'_, C, R>) -> i64 { c.session.int("charid").unwrap_or(0) }
pub async fn dispatch<C: TransactionContext<R::Outbox>, R: repair_runtime::RepairRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    if let Some(result) = rename::dispatch(c, call).await { return Some(result); }
    if let Some(result) = recustomization::dispatch(c, call).await { return Some(result); }
    match call.service {
        "charMgr" => char_mgr::dispatch(c, call).await,
        "paperDollServer" => paper_doll_server::dispatch(c, call).await,
        "corporationSvc" => corporation_svc::dispatch(c, call).await,
        "home_station" => home_station::dispatch(c, call).await,
        "repairSvc" => repair_svc::dispatch(c, call).await,
        _ => None,
    }
}
