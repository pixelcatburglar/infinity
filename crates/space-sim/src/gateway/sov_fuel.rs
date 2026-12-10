//! Exact fuel balance and deposit gateway adapters for the sovereignty hub.
//! Mirrors `sovereignty/fuel/client/external_messenger.py`. Amounts use the
//! client's uint32 boundary; hidden fractional debt remains in the service.
use std::sync::Arc;
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use crate::{lua::{self, gateway::{GatewayInvocationIdentity, GatewayMode, GatewayOperation}},
    services::sov_upgrades::{fuel, model::{Resources, FuelSnapshot}}};
use super::{context::HandlerContext, error::GatewayError,
    message::{self, child, sequential, set, timestamp}, sov_upgrades::{bad, fault, call_error, wire::id}};
pub(crate) const GET: &str = "eve_public.sovereignty.hub.fuel.api.GetRequest";
pub(crate) const ADD: &str = "eve_public.sovereignty.hub.fuel.api.AddRequest";
const SUPPORTED: &[&str] = &[GET, ADD];
pub(crate) fn supported(name: &str) -> bool { SUPPORTED.contains(&name) }
pub(super) fn validate() -> anyhow::Result<()> {
    for name in SUPPORTED { lua::content::protocol::gateway::descriptors(name)?; }
    Ok(())
}
pub(crate) fn snapshot(value: &FuelSnapshot) -> anyhow::Result<DynamicMessage> {
    let mut result = message::response_for(GET)?;
    let mut rows = Vec::with_capacity(value.fuels.len());
    for fuel in &value.fuels {
        let mut row = child(&result.descriptor(), "fuels")?;
        sequential(&mut row, "fuel_type", u64::try_from(fuel.type_id)?)?;
        set(&mut row, "amount", Value::U32(u32::try_from(fuel.amount)?))?;
        set(&mut row, "burned_per_hour", Value::U32(u32::try_from(fuel.burned_per_hour)?))?;
        rows.push(Value::Message(row));
    }
    set(&mut result, "fuels", Value::List(rows))?;
    timestamp(&mut result, "last_updated", value.last_updated)?;
    Ok(result)
}
pub(super) async fn handle(ctx: &HandlerContext<'_>, world: &Arc<crate::space::World>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let user = ctx.require_user()?;
    let identity = ctx.require_online()?;
    let hub = id(request, "hub").map_err(|_| bad())?;
    let deposit = match name {
        GET => None,
        ADD => {
            let item = id(request, "fuel_item").map_err(|_| bad())?;
            let amount = request.get_field_by_name("amount").and_then(|value| value.as_u32()).filter(|value| *value > 0).ok_or_else(bad)?;
            Some((item, i64::from(amount)))
        }
        _ => return Err(bad()),
    };
    let mode = if deposit.is_some() { GatewayMode::Commit } else { GatewayMode::Read };
    let resources = Resources { db: ctx.db.clone(), world: world.clone(), sde: world.sde().clone() };
    let operation: GatewayOperation = Box::new(move || Box::pin(async move {
        if let Some((item, amount)) = deposit {
            fuel::add(resources, identity, hub, item, amount).await.map_err(call_error)?;
            message::response_for(ADD).map_err(fault)
        } else {
            snapshot(&fuel::get(resources, identity, hub).await.map_err(call_error)?).map_err(fault)
        }
    }));
    if mode == GatewayMode::Read && !lua::enabled() { return operation().await; }
    lua::gateway::invoke_gateway(name, request, GatewayInvocationIdentity { user_id: Some(user), character_id: Some(identity.char_id), correlation_uuid: None }, mode, operation).await
}
