//! Shared descriptor-checked skyhook response and notice encoders.
//! Mirrors the original skyhook messenger and notice listener, including the
//! distinct Get.workforce and AllInSolarSystemNotice.effective_workforce fields.
//! Inputs are already-authorised persistent rows and immutable resource facts.
use anyhow::{Context, Result};
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use infinity_storage::dao::skyhooks::{SkyhookRow, StockRow};
use crate::{gateway::message::{self, child, nested, sequential, set, timestamp}, lua::content::sov_infrastructure::Definitions, services::skyhooks::model::Projection};

pub(crate) fn version(definitions: &Definitions) -> Result<DynamicMessage> {
    let mut result = message::named("eve_public.semanticversion.Specification")?;
    for (field, value) in [("major", definitions.major), ("minor", definitions.minor), ("patch", definitions.patch)] { set(&mut result, field, Value::U32(value))?; }
    set(&mut result, "build_tags", Value::List(vec![Value::String(definitions.digest.clone())]))?;
    Ok(result)
}
fn planet<'a>(row: &SkyhookRow, definitions: &'a Definitions) -> Result<&'a infinity_sde::sov_resources::Planet> {
    definitions.resources.planets.iter().find(|planet| planet.planet == row.planet_id).context("missing skyhook planet definition")
}
fn definitions(parent: &mut DynamicMessage, field: &str, row: &SkyhookRow, facts: &Definitions) -> Result<()> {
    let mut values = Vec::new();
    for reagent in &planet(row, facts)?.reagents {
        let mut entry = child(&parent.descriptor(), field)?;
        sequential(&mut entry, "reagent_type", u64::try_from(reagent.type_id)?)?;
        let mut definition = child(&entry.descriptor(), "definition")?;
        for (field, value) in [("amount_per_cycle", reagent.amount_per_cycle), ("secured_percentage", reagent.secured_percentage), ("secured_capacity", reagent.secured_capacity), ("unsecured_capacity", reagent.unsecured_capacity)] { set(&mut definition, field, Value::U32(u32::try_from(value)?))?; }
        let mut period = child(&definition.descriptor(), "cycle_period")?;
        set(&mut period, "seconds", Value::I64(reagent.cycle_period))?;
        nested(&mut definition, "cycle_period", period)?;
        nested(&mut entry, "definition", definition)?;
        values.push(Value::Message(entry));
    }
    set(parent, field, Value::List(values))
}
pub(super) fn simulations(parent: &mut DynamicMessage, field: &str, row: &SkyhookRow, stocks: &[StockRow]) -> Result<()> {
    let mut values = Vec::with_capacity(stocks.len());
    for stock in stocks {
        let mut entry = child(&parent.descriptor(), field)?;
        sequential(&mut entry, "reagent_type", u64::try_from(stock.type_id)?)?;
        let mut simulation = child(&entry.descriptor(), "simulation")?;
        set(&mut simulation, "secured_stock", Value::U32(u32::try_from(stock.secure)?))?;
        set(&mut simulation, "unsecured_stock", Value::U32(u32::try_from(stock.surplus)?))?;
        timestamp(&mut simulation, "last_cycle", row.settled_at - stock.phase)?;
        nested(&mut entry, "simulation", simulation)?;
        values.push(Value::Message(entry));
    }
    set(parent, field, Value::List(values))
}
pub(super) fn fill(parent: &mut DynamicMessage, projection: &Projection, workforce_field: &str) -> Result<()> {
    let row = &projection.row;
    sequential(parent, "skyhook", u64::try_from(row.item_id)?)?;
    set(parent, "active", Value::Bool(row.active))?;
    simulations(parent, "reagent_simulations", row, &projection.stocks)?;
    definitions(parent, "reagent_definitions", row, &projection.definitions)?;
    nested(parent, "planet_resources_definitions_version", version(&projection.definitions)?)?;
    let mut workforce = child(&parent.descriptor(), workforce_field)?;
    let amount = if row.active { planet(row, &projection.definitions)?.workforce } else { 0 };
    set(&mut workforce, "amount", Value::U64(u64::try_from(amount)?))?;
    nested(parent, workforce_field, workforce)?;
    if let (Some(start), Some(end), true) = (row.window_start, row.window_end, row.window_announced) {
        let mut window = child(&parent.descriptor(), "theft_vulnerability")?;
        set(&mut window, "vulnerable", Value::Bool(row.window_open))?;
        timestamp(&mut window, "start", start)?;
        timestamp(&mut window, "end", end)?;
        nested(parent, "theft_vulnerability", window)?;
    } else { set(parent, "unknown", Value::Bool(true))?; }
    Ok(())
}
fn notice(kind: &str, row: &SkyhookRow) -> Result<DynamicMessage> {
    let mut notice = message::named(&format!("eve_public.sovereignty.skyhook.api.{kind}Notice"))?;
    if notice.descriptor().get_field_by_name("solar_system").is_some() { sequential(&mut notice, "solar_system", u64::try_from(row.system_id)?)?; }
    if notice.descriptor().get_field_by_name("planet").is_some() { sequential(&mut notice, "planet", u64::try_from(row.planet_id)?)?; }
    sequential(&mut notice, "skyhook", u64::try_from(row.item_id)?)?;
    Ok(notice)
}
pub(crate) fn simulation_notice(row: &SkyhookRow, stocks: &[StockRow]) -> Result<DynamicMessage> {
    let mut result = notice("ReagentSimulations", row)?;
    simulations(&mut result, "simulations", row, stocks)?;
    Ok(result)
}
pub(crate) fn definitions_notice(row: &SkyhookRow, facts: &Definitions) -> Result<DynamicMessage> {
    let mut result = notice("ReagentDefinitions", row)?;
    definitions(&mut result, "definition", row, facts)?;
    nested(&mut result, "planet_resources_definitions_version", version(facts)?)?;
    Ok(result)
}
pub(crate) fn activation_notice(row: &SkyhookRow) -> Result<DynamicMessage> {
    let mut result = notice("Activation", row)?;
    set(&mut result, "active", Value::Bool(row.active))?;
    Ok(result)
}
pub(crate) fn workforce_notice(row: &SkyhookRow, facts: &Definitions) -> Result<DynamicMessage> {
    let mut result = notice("WorkforceChanged", row)?;
    let amount = if row.active { planet(row, facts)?.workforce } else { 0 };
    set(&mut result, "workforce", Value::U64(u64::try_from(amount)?))?;
    Ok(result)
}
pub(crate) fn all_local_notice(system: i64, projections: &[Projection]) -> Result<DynamicMessage> {
    let mut result = message::named("eve_public.sovereignty.skyhook.api.AllInSolarSystemNotice")?;
    sequential(&mut result, "solar_system", u64::try_from(system)?)?;
    let mut entries = Vec::with_capacity(projections.len());
    for projection in projections {
        let mut entry = child(&result.descriptor(), "skyhooks")?;
        fill(&mut entry, projection, "effective_workforce")?;
        entries.push(Value::Message(entry));
    }
    set(&mut result, "skyhooks", Value::List(entries))?;
    Ok(result)
}
pub(crate) fn window_notice(row: &SkyhookRow, kind: &str) -> Result<DynamicMessage> {
    anyhow::ensure!(["Scheduled", "Started", "Ended"].contains(&kind), "invalid window notice kind");
    let mut result = notice(&format!("TheftVulnerabilityWindow{kind}"), row)?;
    if kind == "Scheduled" { timestamp(&mut result, "start_time", row.window_start.context("missing window start")?)?; }
    if kind != "Ended" { timestamp(&mut result, "end_time", row.window_end.context("missing window end")?)?; }
    Ok(result)
}
