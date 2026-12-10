//! Single workforce response/notice codec for the original messenger and listener.
//! IDs and quantities are checked at the descriptor boundary; configuration and
//! effective state come from the network kernel, never recomputed here.
use anyhow::{Context, Result};
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use crate::{gateway::message::{self, child, nested, sequential, set}, services::workforce::model::{Configuration, State, HubView}};

pub(crate) const CONFIGURED: &str = "eve_public.sovereignty.resource.transfer.workforce.api.ConfiguredNotice";
pub(crate) const STATE_CHANGED: &str = "eve_public.sovereignty.resource.transfer.workforce.api.StateChangedNotice";
const CONFIGURATION: &str = "eve_public.sovereignty.hub.workforce.Configuration";
const STATE: &str = "eve_public.sovereignty.hub.workforce.State";

pub(super) fn id(message: &DynamicMessage, field: &str) -> Result<i64> {
    let identifier = message::msg_field(message, field).context("missing workforce identifier")?;
    let value = identifier.get_field_by_name("sequential").context("missing sequential")?;
    let number = match value.as_ref() {
        Value::U64(value) => i64::try_from(*value)?,
        Value::U32(value) => i64::from(*value),
        _ => anyhow::bail!("invalid workforce identifier type"),
    };
    anyhow::ensure!(number > 0, "invalid workforce identifier");
    Ok(number)
}
fn selected(message: &DynamicMessage, field: &str) -> bool { message.has_field_by_name(field) }
pub(super) fn decode(message: &DynamicMessage) -> Result<Configuration> {
    if selected(message, "inactive") { return Ok(Configuration::Inactive); }
    if selected(message, "transit") { return Ok(Configuration::Transit); }
    if let Some(import) = message::msg_field(message, "import_settings").filter(|_| selected(message, "import_settings")) {
        let values = import.get_field_by_name("sources").context("missing sources")?;
        let sources = values.as_list().context("invalid sources")?.iter().map(|value| id(value.as_message().context("invalid source")?, "source")).collect::<Result<_>>()?;
        return Ok(Configuration::Import { sources });
    }
    if let Some(export) = message::msg_field(message, "export_settings").filter(|_| selected(message, "export_settings")) {
        let destination = if selected(&export, "destination_system") { Some(id(&export, "destination_system")?) }
            else { anyhow::ensure!(selected(&export, "no_destination"), "missing export destination"); None };
        let amount = export.get_field_by_name("amount").and_then(|value| value.as_u64()).context("invalid export amount")?;
        return Ok(Configuration::Export { destination, amount: i64::try_from(amount)? });
    }
    anyhow::bail!("missing workforce mode")
}
pub(crate) fn configuration(value: &Configuration) -> Result<DynamicMessage> {
    let mut result = message::named(CONFIGURATION)?;
    match value {
        Configuration::Inactive => set(&mut result, "inactive", Value::Bool(true))?,
        Configuration::Transit => set(&mut result, "transit", Value::Bool(true))?,
        Configuration::Import { sources } => {
            let mut import = child(&result.descriptor(), "import_settings")?;
            let mut rows = Vec::with_capacity(sources.len());
            for source in sources {
                let mut row = child(&import.descriptor(), "sources")?;
                sequential(&mut row, "source", u64::try_from(*source)?)?;
                rows.push(Value::Message(row));
            }
            set(&mut import, "sources", Value::List(rows))?;
            nested(&mut result, "import_settings", import)?;
        }
        Configuration::Export { destination, amount } => {
            let mut export = child(&result.descriptor(), "export_settings")?;
            if let Some(destination) = destination { sequential(&mut export, "destination_system", u64::try_from(*destination)?)?; }
            else { set(&mut export, "no_destination", Value::Bool(true))?; }
            set(&mut export, "amount", Value::U64(u64::try_from(*amount)?))?;
            nested(&mut result, "export_settings", export)?;
        }
    }
    Ok(result)
}
pub(crate) fn state(value: &State) -> Result<DynamicMessage> {
    let mut result = message::named(STATE)?;
    match value {
        State::Inactive => set(&mut result, "inactive", Value::Bool(true))?,
        State::Transit => { let transit = child(&result.descriptor(), "transit")?; nested(&mut result, "transit", transit)?; }
        State::Import { sources } => {
            let mut import = child(&result.descriptor(), "import_state")?;
            let mut rows = Vec::with_capacity(sources.len());
            for (source, amount) in sources {
                let mut row = child(&import.descriptor(), "sources")?;
                sequential(&mut row, "source", u64::try_from(*source)?)?;
                set(&mut row, "amount", Value::U64(u64::try_from(*amount)?))?;
                rows.push(Value::Message(row));
            }
            set(&mut import, "sources", Value::List(rows))?;
            nested(&mut result, "import_state", import)?;
        }
        State::Export { destination, amount } => {
            let mut export = child(&result.descriptor(), "export_state")?;
            let field = if destination.is_some() { "connected" } else { "disconnected" };
            let mut connection = child(&export.descriptor(), field)?;
            if let Some(destination) = destination {
                sequential(&mut connection, "destination_system", u64::try_from(*destination)?)?;
                set(&mut connection, "exported_quantity", Value::U64(u64::try_from(*amount)?))?;
            } else { set(&mut connection, "local_reserve", Value::U64(u64::try_from(*amount)?))?; }
            nested(&mut export, field, connection)?;
            nested(&mut result, "export_state", export)?;
        }
    }
    Ok(result)
}
pub(super) fn hubs(response: &mut DynamicMessage, hubs: &[HubView]) -> Result<()> {
    let mut rows = Vec::with_capacity(hubs.len());
    for hub in hubs {
        let mut row = child(&response.descriptor(), "hubs")?;
        sequential(&mut row, "hub", u64::try_from(hub.hub)?)?;
        sequential(&mut row, "system", u64::try_from(hub.system)?)?;
        nested(&mut row, "configuration", configuration(&hub.configuration)?)?;
        nested(&mut row, "state", state(&hub.state)?)?;
        rows.push(Value::Message(row));
    }
    set(response, "hubs", Value::List(rows))
}
pub(crate) fn notice(name: &str, hub: i64, system: i64, before: DynamicMessage, after: DynamicMessage) -> Result<DynamicMessage> {
    let mut result = message::named(name)?;
    sequential(&mut result, "hub", u64::try_from(hub)?)?;
    sequential(&mut result, "solar_system", u64::try_from(system)?)?;
    let (old, new) = if name == CONFIGURED { ("old_configuration", "new_configuration") } else { ("old_state", "new_state") };
    nested(&mut result, old, before)?;
    nested(&mut result, new, after)?;
    Ok(result)
}
