//! Public boot metadata for `cache.GetServerVersionAndBuild`.
//! `eve/client/script/util/bugReporting.py:CollectData` unpacks version and build.
//! Values come from the same server configuration as the login handshake; no
//! database, character selection or bug-report submission is involved.
use crate::client::Client;
use infinity_service::call::{Call, CallResult, notify_error};
use marshal::Value;

pub(super) fn dispatch(c: &Client, call: &Call<'_>) -> Option<CallResult> {
    if (call.service, call.method) != ("cache", "GetServerVersionAndBuild") { return None; }
    Some(if !call.args.is_empty() || (!matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(entries) if entries.is_empty())) {
        Err(notify_error(infinity_core::messages::settings_sharing::INVALID))
    } else {
        Ok(Value::tuple([Value::Float(c.cfg.server.boot_version), Value::Int(c.cfg.server.boot_build)]))
    })
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
