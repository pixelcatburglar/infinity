//! Sovereignty upgrade transactions and their immutable committed projections.
//! Client upgrade/fuel gateway adapters share these kernels with Lua and jobs.
//! Dynamic state lives in sov_hub_*; catalogue definitions remain retained Lua content.
pub(crate) mod model;
pub(crate) mod allocation;
pub(crate) mod authority;
pub(crate) mod fuel;
pub(crate) mod operations;
pub mod queries;
pub(crate) mod recovery;
pub(crate) mod simulation;
pub(crate) mod deadlines;
pub(crate) mod transitions;
pub(crate) mod notices;
/// Permanent ownership prevents retail/fixed fallbacks when scripts are absent.
pub(crate) fn claimed(call:&infinity_service::call::Call<'_>)->bool {
    call.service=="sovMgr" && matches!(call.method,"GetSovHubFuelAccessGroup"|"SetSovHubFuelAccessGroup"|"IsOnLocalSovHubFuelAccessGroup")
}
#[cfg(all(test, feature = "tests-services"))]
mod tests;
