//! Shared legacy skyhook request validation, resources and exact Lua claims.
//! Mirrors `sovereigntyResourceSvc`, `orbitalConfiguration` and `sovSvc`.
//! This module answers no service and stores no state; service-specific adapters
//! delegate all durable changes to the shared skyhook transactions.
use crate::client::Client;
use infinity_service::{call::{Call, CallError, notify_error}, identity::Identity};
use marshal::Value;
use super::model::Resources;

pub(crate) fn resources(c: &Client) -> Resources {
    Resources { db: c.db.clone(), sde: c.sde.clone(), world: c.world.clone() }
}

pub(super) fn invalid() -> CallError {
    notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID)
}

pub(crate) fn claimed(call: &Call<'_>) -> bool {
    matches!((call.service, call.method),
        ("colonyResourcesMgr", "GetMyCorporationSkyhooks")
        | ("planetOrbitalRegistryBroker", "GetSettingsInfo" | "UpdateSettings" | "GetTaxRate")
        | ("sovMgr", "AcquireSkyhooks" | "DestroySkyhooks")
        | ("posMgr", "AnchorOrbital" | "UnanchorOrbital"))
}

/// Asset reads remain available from authenticated retained state when Lua is disabled.
pub(crate) fn read_only(call: &Call<'_>) -> bool {
    matches!((call.service, call.method),
        ("colonyResourcesMgr", "GetMyCorporationSkyhooks")
        | ("planetOrbitalRegistryBroker", "GetSettingsInfo" | "GetTaxRate"))
}

pub(super) fn positive(value: &Value) -> Result<i64, CallError> {
    match value { Value::Int(id) if *id > 0 => Ok(*id), _ => Err(invalid()) }
}

pub(super) fn optional_id(value: &Value) -> Result<Option<i64>, CallError> {
    match value { Value::None => Ok(None), _ => positive(value).map(Some) }
}

pub(super) fn boolean(value: &Value) -> Result<bool, CallError> {
    match value { Value::Bool(value) => Ok(*value), Value::Int(0) => Ok(false), Value::Int(1) => Ok(true), _ => Err(invalid()) }
}

pub(super) fn ids(value: &Value) -> Result<Vec<i64>, CallError> {
    match value { Value::List(values) if !values.is_empty() => values.iter().map(positive).collect(), _ => Err(invalid()) }
}

pub(super) fn location(c: &Client, call: &Call<'_>) -> Result<(), CallError> {
    if !call.bound || c.session.int("stationid").is_some()
        || !matches!(call.bind_params, Some(Value::Int(system)) if Some(*system) == c.session.int("solarsystemid")) {
        return Err(invalid());
    }
    Ok(())
}

/// Authenticate the original call once before entering its service adapter.
pub(super) fn validate(c: &Client, call: &Call<'_>) -> Result<Identity, CallError> {
    if !(matches!(call.kwargs, Value::None) || matches!(call.kwargs, Value::Dict(values) if values.is_empty())) {
        return Err(invalid());
    }
    let identity = Identity::from_session(&c.session);
    if identity.char_id <= 0 { return Err(invalid()); }
    Ok(identity)
}
