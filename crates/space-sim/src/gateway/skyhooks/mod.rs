//! Exact authenticated skyhook gateway requests, including real GM operations.
//! Mirrors `sovereignty/skyhook/client/messenger.py`; the shared Lua gateway
//! delegates one captured operation to the existing skyhook business kernel.
//! No request accepts caller-supplied production, ownership or role authority.
pub(crate) mod wire;
use std::sync::Arc;
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use infinity_service::{call::CallError, identity::Identity};
use crate::{lua::{self, gateway::{GatewayInvocationIdentity, GatewayMode, GatewayOperation}}, services::skyhooks::{self, model::Resources}};
use super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::{self, child, sequential, set, timestamp}};

pub(crate) const GET: &str = "eve_public.sovereignty.skyhook.api.GetRequest";
pub(crate) const LOCAL: &str = "eve_public.sovereignty.skyhook.api.GetAllLocalRequest";
pub(crate) const CORPORATION: &str = "eve_public.sovereignty.skyhook.api.GetAllByCorporationRequest";
pub(crate) const ACTIVATE: &str = "eve_public.sovereignty.skyhook.api.ActivateRequest";
pub(crate) const DEACTIVATE: &str = "eve_public.sovereignty.skyhook.api.DeactivateRequest";
pub(crate) const SYSTEMS: &str = "eve_public.sovereignty.skyhook.api.GetSolarSystemsWithTheftVulnerableSkyhooksRequest";
pub(crate) const VULNERABLE: &str = "eve_public.sovereignty.skyhook.api.GetTheftVulnerableSkyhooksInSolarSystemRequest";
pub(crate) const MODIFY: &str = "eve_public.sovereignty.skyhook.api.admin.ModifyReagentsRequest";
pub(crate) const SCHEDULE: &str = "eve_public.sovereignty.skyhook.api.admin.ScheduleTheftVulnerabilityWindowRequest";
const SUPPORTED: &[&str] = &[GET, LOCAL, CORPORATION, ACTIVATE, DEACTIVATE, SYSTEMS, VULNERABLE, MODIFY, SCHEDULE];
/// `google.protobuf.Timestamp` nanosecond normalization and inclusive UTC range.
const NANOS_PER_SECOND: i32 = 1_000_000_000;
const TIMESTAMP_MIN_SECONDS: i64 = -62_135_596_800;
const TIMESTAMP_MAX_SECONDS: i64 = 253_402_300_799;
/// A Windows FILETIME tick has exactly 100 nanoseconds.
const NANOS_PER_FILETIME_TICK: i32 = 100;
pub(crate) fn supported(name: &str) -> bool { SUPPORTED.contains(&name) }
fn bad() -> GatewayError { GatewayError::refusal(FailureCode::BadRequest) }
fn fault(error: impl std::fmt::Display) -> GatewayError { GatewayError::Internal(anyhow::anyhow!("{error}")) }
fn call_error(error: CallError) -> GatewayError {
    match error {
        CallError::Internal(error) => GatewayError::Internal(error),
        CallError::User { dict, .. } => {
            let text = dict.iter().find(|(key, _)| key == "notify").and_then(|(_, value)| value.as_text());
            let code = match text.as_deref() {
                Some(infinity_core::messages::skyhooks::NOT_FOUND) => FailureCode::NotFound,
                Some(infinity_core::messages::skyhooks::INVALID_REAGENTS) => FailureCode::BadRequest,
                _ => FailureCode::Forbidden,
            };
            GatewayError::refusal(code)
        }
    }
}
pub(super) fn validate() -> anyhow::Result<()> {
    for &name in SUPPORTED { lua::content::protocol::gateway::descriptors(name)?; }
    for name in ["ReagentSimulations", "ReagentDefinitions", "AllInSolarSystem", "TheftVulnerabilityWindowScheduled", "TheftVulnerabilityWindowStarted", "TheftVulnerabilityWindowEnded", "Activation", "WorkforceChanged"] {
        message::named(&format!("eve_public.sovereignty.skyhook.api.{name}Notice"))?;
    }
    Ok(())
}
fn id(request: &DynamicMessage, field: &str) -> Result<i64, GatewayError> {
    let identifier = message::msg_field(request, field).ok_or_else(bad)?;
    let value = identifier.get_field_by_name("sequential").ok_or_else(bad)?;
    let number = value.as_u64().or_else(|| value.as_u32().map(u64::from)).and_then(|v| i64::try_from(v).ok()).filter(|v| *v > 0).ok_or_else(bad)?;
    Ok(number)
}
fn at(request: &DynamicMessage, field: &str) -> Result<i64, GatewayError> {
    if !request.has_field_by_name(field) { return Err(bad()); }
    let value = message::msg_field(request, field).ok_or_else(bad)?;
    let seconds = value.get_field_by_name("seconds").and_then(|v| v.as_i64()).ok_or_else(bad)?;
    let nanos = value.get_field_by_name("nanos").and_then(|v| v.as_i32()).ok_or_else(bad)?;
    if !(0..NANOS_PER_SECOND).contains(&nanos) || !(TIMESTAMP_MIN_SECONDS..=TIMESTAMP_MAX_SECONDS).contains(&seconds) { return Err(bad()); }
    let ticks = i128::from(infinity_core::consts::FILETIME_UNIX_EPOCH) + i128::from(infinity_core::time::filetime_ticks_from_seconds(1)) * i128::from(seconds) + i128::from(nanos / NANOS_PER_FILETIME_TICK);
    i64::try_from(ticks).map_err(|_| bad())
}
enum Operation {
    Get(i64), Local(i64), Corporation(i64), Active(i64, bool), Systems, Vulnerable(i64),
    Modify(i64, Vec<skyhooks::storage::ReagentChange>), Schedule(i64, i64, i64),
}
fn decode(name: &str, request: &DynamicMessage, identity: Identity) -> Result<Operation, GatewayError> {
    Ok(match name {
        GET => Operation::Get(id(request, "skyhook")?),
        LOCAL => Operation::Local(identity.system_id.ok_or_else(bad)?),
        CORPORATION => Operation::Corporation(id(request, "corporation")?),
        ACTIVATE | DEACTIVATE => Operation::Active(id(request, "skyhook")?, name == ACTIVATE),
        SYSTEMS => Operation::Systems,
        VULNERABLE => Operation::Vulnerable(id(request, "solar_system")?),
        SCHEDULE => Operation::Schedule(id(request, "skyhook")?, at(request, "vulnerability_start")?, at(request, "vulnerability_end")?),
        MODIFY => {
            let values = request.get_field_by_name("reagents").ok_or_else(bad)?;
            let mut changes = Vec::new();
            for value in values.as_list().ok_or_else(bad)? {
                let reagent = value.as_message().ok_or_else(bad)?;
                // The original GM client still sends the deprecated reagent field.
                let type_id = if reagent.has_field_by_name("reagent_type") { id(reagent, "reagent_type")? } else { id(reagent, "reagent")? };
                let quantity = |field| reagent.get_field_by_name(field).and_then(|v| v.as_u32()).map(i64::from).ok_or_else(bad);
                let last_cycle = if reagent.has_field_by_name("now") {
                    if reagent.get_field_by_name("now").and_then(|v| v.as_bool()) != Some(true) { return Err(bad()); }
                    infinity_core::time::filetime_now()
                } else { at(reagent, "timestamp")? };
                changes.push(skyhooks::storage::ReagentChange { type_id: i32::try_from(type_id).map_err(|_| bad())?, secured: quantity("secured_stock")?, unsecured: quantity("unsecured_stock")?, last_cycle });
            }
            if changes.is_empty() { return Err(bad()); }
            Operation::Modify(id(request, "skyhook")?, changes)
        }
        _ => return Err(bad()),
    })
}
pub(super) async fn handle(ctx: &HandlerContext<'_>, world: &Arc<crate::space::World>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let user = ctx.require_user()?;
    let identity = ctx.require_online()?;
    let operation = decode(name, request, identity)?;
    let mode = if matches!(operation, Operation::Active(..) | Operation::Modify(..) | Operation::Schedule(..)) { GatewayMode::Commit } else { GatewayMode::Read };
    let resources = Resources { db: ctx.db.clone(), sde: world.sde().clone(), world: world.clone() };
    let name_owned = SUPPORTED.iter().copied().find(|candidate| *candidate == name).ok_or_else(bad)?;
    let invoke: GatewayOperation = Box::new(move || Box::pin(execute(resources, identity, name_owned, operation)));
    if mode == GatewayMode::Read && !lua::enabled() { return invoke().await; }
    lua::gateway::invoke_gateway(name, request, GatewayInvocationIdentity { user_id: Some(user), character_id: Some(identity.char_id), correlation_uuid: None }, mode, invoke).await
}
async fn execute(resources: Resources, identity: Identity, name: &str, operation: Operation) -> Result<DynamicMessage, GatewayError> {
    let mut response = message::response_for(name).map_err(fault)?;
    match operation {
        Operation::Get(item) => {
            let row = skyhooks::queries::get(resources, identity, item).await.map_err(call_error)?;
            wire::fill(&mut response, &row, "workforce").map_err(fault)?;
        }
        Operation::Local(system) | Operation::Corporation(system) => {
            let local = name == LOCAL;
            let rows = skyhooks::queries::list(resources, identity, local.then_some(system), (!local).then_some(system)).await.map_err(call_error)?;
            if local { sequential(&mut response, "solar_system", u64::try_from(system).map_err(fault)?).map_err(fault)?; }
            let mut entries = Vec::with_capacity(rows.len());
            for row in rows {
                let mut entry = child(&response.descriptor(), "skyhooks").map_err(fault)?;
                wire::fill(&mut entry, &row, "workforce").map_err(fault)?;
                entries.push(Value::Message(entry));
            }
            set(&mut response, "skyhooks", Value::List(entries)).map_err(fault)?;
        }
        Operation::Active(item, active) => skyhooks::transitions::set_active(resources, identity, item, active).await.map_err(call_error)?,
        Operation::Modify(item, changes) => {
            let row = skyhooks::storage::modify(resources, identity, item, changes).await.map_err(call_error)?;
            wire::simulations(&mut response, "reagent_simulations", &row.row, &row.stocks).map_err(fault)?;
        }
        Operation::Schedule(item, start, end) => skyhooks::deadlines::admin_window(resources, identity, item, start, end).await.map_err(call_error)?,
        Operation::Systems | Operation::Vulnerable(_) => {
            let system = match operation { Operation::Vulnerable(system) => Some(system), _ => None };
            let rows = skyhooks::queries::vulnerable(resources, system).await.map_err(call_error)?;
            let mut entries = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for row in rows {
                if system.is_none() {
                    if seen.insert(row.system_id) {
                        let mut entry = child(&response.descriptor(), "solar_systems").map_err(fault)?;
                        set(&mut entry, "sequential", Value::U32(u32::try_from(row.system_id).map_err(fault)?)).map_err(fault)?;
                        entries.push(Value::Message(entry));
                    }
                } else {
                    let mut entry = child(&response.descriptor(), "skyhooks").map_err(fault)?;
                    sequential(&mut entry, "skyhook", u64::try_from(row.item_id).map_err(fault)?).map_err(fault)?;
                    sequential(&mut entry, "planet", u64::try_from(row.planet_id).map_err(fault)?).map_err(fault)?;
                    timestamp(&mut entry, "start", row.window_start.ok_or_else(bad)?).map_err(fault)?;
                    timestamp(&mut entry, "expiry", row.window_end.ok_or_else(bad)?).map_err(fault)?;
                    entries.push(Value::Message(entry));
                }
            }
            set(&mut response, if system.is_some() { "skyhooks" } else { "solar_systems" }, Value::List(entries)).map_err(fault)?;
        }
    }
    Ok(response)
}

#[cfg(all(test, feature = "tests-gateway"))]
pub(crate) mod tests;
