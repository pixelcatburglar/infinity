//! Complete owner-private protobuf projections and notices.
//! Mirrors mercenary-den data parsers and notice_listener.py using the embedded
//! descriptors, settled durable rows and retained immutable policy. No activity
//! messages or synthetic consumer-capture data are produced here.
use anyhow::{Context, Result};
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use crate::{gateway::message::{self, child, nested, sequential, set, timestamp}, services::mercenary_dens::model::Projection};
/// Content workforce percentages use the ordinary hundred-unit percentage scale.
const PERCENT_SCALE: i64 = 100;

fn number(parent: &mut DynamicMessage, field: &str, value: i64) -> Result<()> {
    set(parent, field, Value::U32(u32::try_from(value)?))
}
fn stage(projection: &Projection, level: i64) -> Result<i32> {
    let index = projection.definitions.stages.iter().position(|stage| (stage.minimum..=stage.maximum).contains(&level)).context("den level outside retained policy")?;
    // DevelopmentStage and AnarchyStage reserve zero for UNSPECIFIED.
    Ok(i32::try_from(index + 1)?)
}
pub(crate) fn simulation(projection: &Projection) -> Result<DynamicMessage> {
    let row = &projection.row;
    let mut result = message::named("eve_public.sovereignty.mercenaryden.EvolutionSimulation")?;
    set(&mut result, if row.evolution_paused_at.is_some() { "paused" } else { "started" }, Value::Bool(true))?;
    for (field, level, at, remainder) in [("development", row.development, row.development_at, row.development_remainder), ("anarchy", row.anarchy, row.anarchy_at, row.anarchy_remainder)] {
        let mut axis = child(&result.descriptor(), field)?;
        number(&mut axis, "level", level)?;
        set(&mut axis, "stage", Value::EnumNumber(stage(projection, level)?))?;
        match row.evolution_paused_at {
            Some(paused) => timestamp(&mut axis, "paused_at", paused)?,
            None => timestamp(&mut axis, "simulated_at", at - remainder)?,
        }
        nested(&mut result, field, axis)?;
    }
    Ok(result)
}
fn evolution_definition(projection: &Projection) -> Result<DynamicMessage> {
    let mut result = message::named("eve_public.sovereignty.mercenaryden.EvolutionDefinition")?;
    for field in ["development", "anarchy"] {
        let mut axis = child(&result.descriptor(), field)?;
        number(&mut axis, "unit_increase_time_seconds", projection.definitions.evolution_seconds)?;
        let mut stages = Vec::with_capacity(projection.definitions.stages.len());
        for (index, definition) in projection.definitions.stages.iter().enumerate() {
            let mut band = child(&axis.descriptor(), "stages")?;
            set(&mut band, "stage", Value::EnumNumber(i32::try_from(index + 1)?))?;
            number(&mut band, "level_lower_bound", definition.minimum)?;
            number(&mut band, "level_upper_bound", definition.maximum)?;
            if field == "anarchy" {
                let consumption = projection.workforce_basis * definition.workforce_percent / PERCENT_SCALE;
                set(&mut band, "workforce_consumption", Value::U64(u64::try_from(consumption)?))?;
            }
            stages.push(Value::Message(band));
        }
        set(&mut axis, "stages", Value::List(stages))?;
        nested(&mut result, field, axis)?;
    }
    Ok(result)
}
fn infomorph_definition(projection: &Projection) -> Result<DynamicMessage> {
    let policy = &projection.definitions;
    let mut result = message::named("eve_public.sovereignty.mercenaryden.InfomorphsGenerationDefinition")?;
    sequential(&mut result, "infomorph_type", u64::try_from(policy.infomorph_type)?)?;
    number(&mut result, "cargo_capacity", policy.capacity)?;
    set(&mut result, "generation_tick_seconds", Value::U64(u64::try_from(policy.production_seconds)?))?;
    let mut bands = Vec::with_capacity(policy.stages.len());
    for (index, definition) in policy.stages.iter().enumerate() {
        let mut band = child(&result.descriptor(), "generation_bands")?;
        set(&mut band, "stage", Value::EnumNumber(i32::try_from(index + 1)?))?;
        number(&mut band, "lower_band", definition.yield_min)?;
        number(&mut band, "upper_band", definition.yield_max)?;
        bands.push(Value::Message(band));
    }
    set(&mut result, "generation_bands", Value::List(bands))?;
    Ok(result)
}
pub(crate) fn owner(response: &mut DynamicMessage, projection: &Projection) -> Result<()> {
    let row = &projection.row;
    let mut attributes = child(&response.descriptor(), "attributes")?;
    for (field, value) in [("type", i64::from(row.type_id)), ("owner", row.owner_id), ("skyhook", row.skyhook_id), ("solar_system", row.system_id), ("planet", row.planet_id)] {
        sequential(&mut attributes, field, u64::try_from(value)?)?;
    }
    nested(response, "attributes", attributes)?;
    set(response, "enabled", Value::Bool(row.enabled))?;
    set(response, "cargo_extraction_enabled", Value::Bool(projection.cargo_extraction_enabled))?;
    sequential(response, "skyhook_owner", u64::try_from(projection.skyhook_owner)?)?;
    let mut evolution = child(&response.descriptor(), "evolution")?;
    nested(&mut evolution, "definition", evolution_definition(projection)?)?;
    nested(&mut evolution, "simulation", simulation(projection)?)?;
    nested(response, "evolution", evolution)?;
    let mut infomorphs = child(&response.descriptor(), "infomorphs")?;
    nested(&mut infomorphs, "definition", infomorph_definition(projection)?)?;
    let mut contents = child(&infomorphs.descriptor(), "contents")?;
    number(&mut contents, "infomorphs_count", row.infomorphs)?;
    timestamp(&mut contents, "last_generation_tick", row.production_at - row.production_remainder)?;
    nested(&mut infomorphs, "contents", contents)?;
    nested(response, "infomorphs", infomorphs)
}
pub(crate) fn evolution_notice(projection: &Projection) -> Result<DynamicMessage> {
    let mut result = message::named("eve_public.sovereignty.mercenaryden.api.EvolutionStateChangedNotice")?;
    sequential(&mut result, "mercenary_den", u64::try_from(projection.row.item_id)?)?;
    nested(&mut result, "state", simulation(projection)?)?;
    Ok(result)
}
pub(crate) fn definitions_notice(projection: &Projection) -> Result<DynamicMessage> {
    let mut result = message::named("eve_public.sovereignty.mercenaryden.api.DefinitionsUpdatedNotice")?;
    sequential(&mut result, "mercenary_den", u64::try_from(projection.row.item_id)?)?;
    nested(&mut result, "evolution", evolution_definition(projection)?)?;
    nested(&mut result, "infomorphs", infomorph_definition(projection)?)?;
    Ok(result)
}
