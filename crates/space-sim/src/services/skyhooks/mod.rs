//! Orbital skyhook economy, independent ownership and retained production.
//! Mirrors sovereignty/skyhook/client and orbitalSkyhook space components.
//! Uses game.skyhooks, skyhook_reagents/settings and ordinary items/wallets.
//! Planetary industry, Hub upgrades and workforce transport are separate features.
pub(crate) mod model;
pub(crate) mod authority;
pub(crate) mod production;
pub(crate) mod storage;
pub(crate) mod settings;
pub(crate) mod ownership;
pub(crate) mod transitions;
pub(crate) mod queries;
pub(crate) mod deployment;
pub(crate) mod components;
pub(crate) mod theft;
pub(crate) mod combat;
pub(crate) mod deadlines;
pub mod recovery;
pub(crate) mod notices;
pub(crate) mod colony_resources_mgr;
pub(crate) mod planet_orbital_registry_broker;
pub(crate) mod rpc;
mod sov_mgr;
mod pos_mgr;

/// Route the authenticated legacy invocation to its one service adapter.
pub(crate) async fn dispatch(c: &mut crate::client::Client, call: &infinity_service::call::Call<'_>) -> infinity_service::call::CallResult {
    let identity = rpc::validate(c, call)?;
    match call.service {
        "colonyResourcesMgr" if call.method == "GetMyCorporationSkyhooks" => colony_resources_mgr::list(c, call).await,
        "planetOrbitalRegistryBroker" => planet_orbital_registry_broker::run(c, call).await,
        "sovMgr" => sov_mgr::run(c, call, identity).await,
        "posMgr" => pos_mgr::run(c, call, identity).await,
        _ => Err(rpc::invalid()),
    }
}

#[cfg(all(test,feature="tests-content"))]
mod tests;
#[cfg(all(test,feature="tests-services"))]
mod route_tests;
