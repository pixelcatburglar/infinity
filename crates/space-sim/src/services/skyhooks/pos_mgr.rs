//! `posMgr` orbital anchoring adapters for `menusvc.py`.
//! Shared deployment validates static capabilities and persists game.skyhooks;
//! unsupported unanchoring is refused rather than deleting an orbital. Tower
//! configuration remains with the existing POS compatibility handlers.
use crate::client::Client;
use infinity_service::{call::{Call, CallResult}, identity::Identity};
use marshal::Value;
use super::rpc::{invalid, location, positive, resources};

pub(super) async fn run(c: &Client, call: &Call<'_>, identity: Identity) -> CallResult {
    location(c, call)?;
    let [item] = call.args else { return Err(invalid()) };
    let unanchor = match call.method {
        "AnchorOrbital" => false,
        "UnanchorOrbital" => true,
        _ => return Err(invalid()),
    };
    super::deployment::anchor(resources(c), identity, positive(item)?, unanchor).await?;
    Ok(Value::None)
}
