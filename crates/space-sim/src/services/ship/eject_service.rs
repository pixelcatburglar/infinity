//! Independent `eject` RPC used by menuSvcExtras/invItemFunctions.py.
//! Persistent inventory and scene changes are owned by the release consumer;
//! this service neither binds a ship moniker nor changes the selected hull.
use crate::{client::Client}; use infinity_service::call::{Call, CallResult};

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.method {
        "LaunchShipOrContainerFromWreckOrContainer" => Some(super::space_items::release::release(c, call).await),
        _ => None,
    }
}
