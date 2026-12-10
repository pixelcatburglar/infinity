//! The single upgrade response and notice codec used by the original client.
//! `upgrades/client/proto_parsers.py` reads definitions and (hub,type) identifiers;
//! priority is the input order. Economic state is never inferred from the wire.
use anyhow::{Context, Result};
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use crate::{gateway::message::{self, child, nested, sequential, set, timestamp},
    lua::content::sov_upgrades::{Definitions, UpgradeDefinition},
    services::sov_upgrades::model::{HubUpgrades, UpgradeConfiguration}};

pub(crate) const CONFIGURED: &str = "eve_public.sovereignty.hub.upgrade.api.HubUpgradesConfiguredNotice";
pub(crate) const SIMULATED: &str = "eve_public.sovereignty.hub.upgrade.api.HubUpgradesSimulatedNotice";
const DEFINITION: &str = "eve_public.sovereignty.hub.upgrade.Definition";
const HUB_UPGRADES: &str = "eve_public.sovereignty.hub.upgrade.HubUpgrades";

pub(crate) fn id(message: &DynamicMessage, field: &str) -> Result<i64> {
    identifier(&message::msg_field(message, field).context("missing identifier")?)
}
fn identifier(message: &DynamicMessage) -> Result<i64> {
    let value = message.get_field_by_name("sequential").context("missing sequential")?;
    let number = match value.as_ref() {
        Value::U64(value) => i64::try_from(*value)?,
        Value::U32(value) => i64::from(*value),
        Value::I64(value) => *value,
        Value::I32(value) => i64::from(*value),
        _ => anyhow::bail!("invalid identifier wire type"),
    };
    anyhow::ensure!(number > 0, "nonpositive identifier");
    Ok(number)
}
pub(super) fn decode_configuration(request: &DynamicMessage) -> Result<(Vec<i64>, Vec<UpgradeConfiguration>)> {
    let values = request.get_field_by_name("new_upgrades").context("missing new upgrades")?;
    let new_upgrades = values.as_list().context("invalid new upgrades")?.iter()
        .map(|value| identifier(value.as_message().context("invalid upgrade item")?)).collect::<Result<Vec<_>>>()?;
    let values = request.get_field_by_name("configuration").context("missing configuration")?;
    let configuration = values.as_list().context("invalid configuration")?.iter().map(|value| {
        let row = value.as_message().context("invalid configuration row")?;
        Ok(UpgradeConfiguration { type_id: i32::try_from(id(row, "upgrade_type")?)?,
            online: row.get_field_by_name("online").and_then(|value| value.as_bool()).context("invalid online")? })
    }).collect::<Result<Vec<_>>>()?;
    Ok((new_upgrades, configuration))
}
pub(crate) fn definition(value: &UpgradeDefinition) -> Result<DynamicMessage> {
    let mut result = message::named(DEFINITION)?;
    sequential(&mut result, "installation_type", u64::try_from(value.type_id)?)?;
    for (name, value) in [("power_required", value.power_required), ("workforce_required", value.workforce_required),
        ("power_produced", value.power_produced), ("workforce_produced", value.workforce_produced)] {
        set(&mut result, name, Value::U64(u64::try_from(value)?))?;
    }
    if let Some(fuel) = value.fuel.first() {
        sequential(&mut result, "fuel_type", u64::try_from(fuel.type_id)?)?;
        set(&mut result, "fuel_consumption_per_hour", Value::U32(u32::try_from(fuel.per_hour)?))?;
        set(&mut result, "fuel_startup_cost", Value::U32(u32::try_from(fuel.startup)?))?;
    }
    if let Some(group) = &value.mutually_exclusive_group { set(&mut result, "mutually_exclusive_group", Value::String(group.clone()))?; }
    Ok(result)
}
pub(crate) fn hub_upgrades(value: &HubUpgrades, definitions: &Definitions) -> Result<DynamicMessage> {
    let mut result = message::named(HUB_UPGRADES)?;
    sequential(&mut result, "hub", u64::try_from(value.hub)?)?;
    timestamp(&mut result, "last_updated", value.last_updated)?;
    let mut rows = Vec::with_capacity(value.upgrades.len());
    for installed in &value.upgrades {
        let definition = definitions.upgrade(installed.type_id).context("installed upgrade absent from retained package")?;
        let mut row = child(&result.descriptor(), "upgrades")?;
        let mut identifier = child(&row.descriptor(), "identifier")?;
        sequential(&mut identifier, "hub", u64::try_from(value.hub)?)?;
        sequential(&mut identifier, "upgrade_type", u64::try_from(installed.type_id)?)?;
        nested(&mut row, "identifier", identifier)?;
        let mut attributes = child(&row.descriptor(), "attributes")?;
        nested(&mut attributes, "definition", self::definition(definition)?)?;
        set(&mut attributes, "power_state", Value::EnumNumber(installed.power_state))?;
        nested(&mut row, "attributes", attributes)?;
        rows.push(Value::Message(row));
    }
    set(&mut result, "upgrades", Value::List(rows))?;
    Ok(result)
}
pub(crate) fn notice(name: &str, value: &HubUpgrades, definitions: &Definitions) -> Result<DynamicMessage> {
    let mut result = message::named(name)?;
    nested(&mut result, "hub_upgrades", hub_upgrades(value, definitions)?)?;
    Ok(result)
}
