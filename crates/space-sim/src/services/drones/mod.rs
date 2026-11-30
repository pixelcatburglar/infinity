//! Drone commands follow the client entity moniker and ship service contracts.
//! Michelle receives drone state through bootstrap and state notifications; it
//! does not issue a remote GetDroneState call. Salvage work runs through the
//! shared wreck recovery settlement and delivers real cargo on ship contact;
//! a reconnect command rebinds owned, uncontrolled drones to the current ship.

pub(crate) mod inventory;
pub(crate) mod mining;
pub(crate) mod worker;
pub(crate) mod salvage;
pub(crate) mod settings;
mod entity;

use crate::client::Client;
use infinity_service::call::{Call, CallResult};

pub(crate) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service == "entity" { Some(entity::dispatch(c, call).await) } else { None }
}

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-economy", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-social", feature = "tests-space", feature = "tests-slash")))]
pub(crate) mod tests;
