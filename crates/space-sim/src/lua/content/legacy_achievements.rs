//! Startup-only legacy task-tracker policy compiler.
//! Mirrors `monolith_task_tracker/common/achievementLoader.py` (integer IDs,
//! statistic-name lookup) and `task.py` (AND conditions). Native achievements
//! and achievementevents rows are the only definition source. Original Lua owns
//! thresholds and typed fact-to-statistic mappings; Rust validates the immutable
//! projection. No runtime Lua, rewards,
//! localization copies, configuration overrides or UUID achievement bridge exist.
use std::collections::BTreeMap;
use anyhow::{ensure, Context, Result};
use infinity_sde::{legacy_achievements::{Achievement, Condition, Definitions, Measure, ServerRule}, rows::legacy_achievements::Row};
use mlua::{Lua, Table, Value};
use serde::Deserialize;

/// Server-authored mapping version, independent of the imported client build.
const SOURCE: &str = include_str!("../../../lua/content/legacy_achievements/policy.lua");

#[derive(Deserialize)]
struct NativeCondition {
    statistic: i64,
    #[serde(rename = "targetValue")]
    target: i64,
}
#[derive(Deserialize)]
struct NativeAchievement {
    #[serde(rename = "_key")]
    key: i64,
    #[serde(rename = "achievementID")]
    id: i64,
    #[serde(rename = "isEnabled")]
    enabled: bool,
    #[serde(rename = "isClientAchievement")]
    client: bool,
    #[serde(rename = "simpleConditions")]
    conditions: BTreeMap<String, NativeCondition>,
}
#[derive(Deserialize)]
struct NativeEvent {
    #[serde(rename = "_key")]
    key: i64,
    name: String,
}

fn key(value: &str) -> Result<i64> {
    let key: i64 = value.parse().context("invalid legacy static row key")?;
    ensure!(key > 0 && value == key.to_string(), "noncanonical legacy static row key");
    Ok(key)
}

/// Called by the sole SDE startup loader before publishing its immutable Sde.
/// Raw rows and the compiler VM are dropped after this call.
pub(crate) fn compile(achievements: Vec<Row>, events: Vec<Row>) -> Result<Definitions> {
    ensure!(!achievements.is_empty() && !events.is_empty(), "missing legacy achievement static data");
    let lua = Lua::new();
    let config = infinity_config::lua::LuaConfig::default();
    let input = lua.create_table()?;
    let symbols = lua.create_table()?;
    use infinity_core::consts::{GROUP_CAPSULE, FLAG_FITTING_FIRST, FLAG_MED_SLOT_FIRST, FLAG_HI_SLOT_FIRST, FLAG_FITTING_LAST};
    symbols.set("capsule_group", GROUP_CAPSULE)?;
    symbols.set("probe_launching", infinity_core::consts::dogma::EFFECT_PROBE_LAUNCHING)?;
    symbols.set("low_slots", lua.create_sequence_from(FLAG_FITTING_FIRST..FLAG_MED_SLOT_FIRST)?)?;
    symbols.set("medium_slots", lua.create_sequence_from(FLAG_MED_SLOT_FIRST..FLAG_HI_SLOT_FIRST)?)?;
    symbols.set("high_slots", lua.create_sequence_from(FLAG_HI_SLOT_FIRST..=FLAG_FITTING_LAST)?)?;
    input.set("symbols", symbols)?;
    let event_input = lua.create_table()?;
    for (index, row) in events.into_iter().enumerate() {
        let id = key(&row.key)?;
        let event: NativeEvent = serde_json::from_str(&row.data).context("invalid legacy achievement event")?;
        ensure!(id == event.key && !event.name.is_empty(), "invalid legacy achievement event identity");
        let value = lua.create_table()?;
        value.set("key", id)?;
        value.set("name", event.name)?;
        event_input.set(index + 1, value)?;
    }
    input.set("events", event_input)?;
    let achievement_input = lua.create_table()?;
    for (index, row) in achievements.into_iter().enumerate() {
        let id = key(&row.key)?;
        let achievement: NativeAchievement = serde_json::from_str(&row.data).context("invalid legacy achievement")?;
        let value = lua.create_table()?;
        value.set("key", id)?;
        value.set("embedded_key", achievement.key)?;
        value.set("id", achievement.id)?;
        value.set("enabled", achievement.enabled)?;
        value.set("client", achievement.client)?;
        let conditions = lua.create_table()?;
        for (index, condition) in achievement.conditions.into_values().enumerate() {
            ensure!(condition.statistic > 0 && condition.target >= 0, "invalid legacy achievement condition");
            let value = lua.create_table()?;
            value.set("statistic", condition.statistic)?;
            value.set("target", condition.target)?;
            conditions.set(index + 1, value)?;
        }
        value.set("conditions", conditions)?;
        achievement_input.set(index + 1, value)?;
    }
    input.set("achievements", achievement_input)?;
    let wrapper = format!("local input = ...\nlocal exports = (function()\n{SOURCE}\nend)()\nreturn exports.Compile(input)");
    let result = super::policy::run_closed(&lua, &wrapper, &config, (input,), None)?;
    let Value::Table(result) = result else { anyhow::bail!("legacy achievement compiler must return a table"); };
    let achievements: Table = result.get("achievements")?;
    let mut compiled = Vec::with_capacity(achievements.raw_len());
    for achievement in achievements.sequence_values::<Table>() {
        let achievement = achievement?;
        let conditions: Table = achievement.get("conditions")?;
        let conditions = conditions.sequence_values::<Table>().map(|condition| {
            let condition = condition?;
            Ok(Condition { event: condition.get("event")?, target: condition.get("target")? })
        }).collect::<mlua::Result<Vec<_>>>()?;
        compiled.push(Achievement {
            id: achievement.get("id")?, enabled: achievement.get("enabled")?,
            client: achievement.get("client")?, conditions,
        });
    }
    let rules: Table = result.get("rules")?;
    let rules = rules.sequence_values::<Table>().map(|rule| {
        let rule = rule?;
        let measure = match rule.get::<String>("measure")?.as_str() {
            "count" => Measure::Count,
            "quantity" => Measure::Quantity,
            "cycles" => Measure::Cycles,
            _ => return Err(mlua::Error::runtime("unknown legacy fact measure")),
        };
        Ok(ServerRule {
            kind: rule.get("kind")?, event: rule.get("event")?, measure,
            type_ids: rule.get::<Table>("type_ids")?.sequence_values::<i32>().collect::<mlua::Result<_>>()?,
            group_ids: rule.get::<Table>("group_ids")?.sequence_values::<i32>().collect::<mlua::Result<_>>()?,
            exclude_group_ids: rule.get::<Table>("exclude_group_ids")?.sequence_values::<i32>().collect::<mlua::Result<_>>()?,
            slot_flags: rule.get::<Table>("slot_flags")?.sequence_values::<i32>().collect::<mlua::Result<_>>()?,
            effect_ids: rule.get::<Table>("effect_ids")?.sequence_values::<i64>().collect::<mlua::Result<_>>()?,
        })
    }).collect::<mlua::Result<Vec<_>>>()?;
    Definitions::from_compiled(compiled)?.with_server_rules(rules)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
