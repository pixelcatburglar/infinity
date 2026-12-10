//! Startup-only achievement policy compilation from original Lua and JSON.
//! Mirrors achievement contribution-method and milestone selection semantics;
//! catalogue values remain exclusively in verified ACHV. Existing closed VM
//! budgets are reused. Live matching, receipts and fulfillment never use Lua.
use anyhow::{ensure, Context, Result};
use infinity_content::{achievements::{Achievements, Reward, RewardPayload}, character_titles::Titles};
use infinity_sde::{achievement_policy::{Binding, Definitions, Matching, SelectedSettlement, Settlement}, map::Map, types::Types};
use mlua::{Lua, Table, Value};

const SOURCE: &str = include_str!("../../../lua/content/achievement_progression/policy.lua");
const DATA: &str = include_str!("../../../lua/content/achievement_progression/policy.json");

pub(crate) fn compile(catalogue: &Achievements, types: &Types, map: &Map, titles: &Titles) -> Result<Definitions> {
    fn validate_rewards(rewards: &[Reward], types: &Types, titles: &Titles) -> Result<()> {
        for reward in rewards {
            match &reward.payload {
                RewardPayload::Item { type_id, .. } => {
                    let id = i32::try_from(*type_id).context("achievement item type exceeds inventory identity")?;
                    ensure!(types.get(id).is_some(), "unknown achievement reward item type {id}");
                },
                RewardPayload::Title(id) => ensure!(titles.contains(id), "unknown achievement reward title"),
                _ => {},
            }
        }
        Ok(())
    }
    for achievement in catalogue.achievements() {
        for milestone in &achievement.milestones { validate_rewards(&milestone.rewards, types, titles)?; }
    }
    for category in catalogue.categories() {
        for milestone in &category.milestones { validate_rewards(&milestone.rewards, types, titles)?; }
    }
    let lua = Lua::new();
    let config = infinity_config::lua::LuaConfig::default();
    let input = lua.create_table()?;
    input.set("authored", super::super::json::decode(&lua, serde_json::from_str(DATA)?, "authored", 0)?)?;
    input.set("methods", lua.create_sequence_from(catalogue.methods().map(|method| method.id))?)?;
    let systems = lua.create_table()?;
    for (index, system) in map.systems().filter(|system| system.security.is_some_and(f64::is_finite)).enumerate() {
        let value = lua.create_table()?;
        value.set("id", system.solar_system_id.to_string())?;
        value.set("security", system.security)?;
        systems.set(index + 1, value)?;
    }
    input.set("systems", systems)?;
    let milestones = lua.create_table()?;
    let mut ordinal = 0;
    let mut add = |source, milestone, category, points, rewards: &[Reward]| -> mlua::Result<()> {
        let value = lua.create_table()?;
        value.set("source", infinity_content::uuid_text::format(&source))?;
        value.set("milestone", infinity_content::uuid_text::format(&milestone))?;
        value.set("category", category)?;
        value.set("points", points)?;
        value.set("reward_ids", lua.create_sequence_from(rewards.iter().map(|reward| infinity_content::uuid_text::format(&reward.id)))?)?;
        ordinal += 1;
        milestones.set(ordinal, value)
    };
    for achievement in catalogue.achievements() {
        for milestone in &achievement.milestones { add(achievement.id, milestone.id, false, milestone.category_points, &milestone.rewards)?; }
    }
    for category in catalogue.categories() {
        for milestone in &category.milestones { add(category.id, milestone.id, true, 0, &milestone.rewards)?; }
    }
    input.set("milestones", milestones)?;
    let wrapper = format!("local input = ...\nlocal exports = (function()\n{SOURCE}\nend)()\nreturn exports.Compile(input)");
    let result = super::policy::run_closed(&lua, &wrapper, &config, (input,), None)?;
    let Value::Table(result) = result else { anyhow::bail!("achievement compiler must return a table"); };
    let matching = match result.get::<String>("matching")?.as_str() {
        "and_keys_or_values" => Matching::AllParametersAnyValue,
        _ => anyhow::bail!("unsupported achievement matching policy"),
    };
    ensure!(result.get::<String>("scoring")? == "incremental_milestone_points", "unsupported achievement scoring policy");
    ensure!(result.get::<String>("rewards")? == "all_milestone_rewards", "unsupported achievement reward selection");
    let bindings: Table = result.get("bindings")?;
    let bindings = bindings.sequence_values::<Table>().map(|binding| {
        let binding = binding?;
        Ok(Binding { method: binding.get("method")?, kind: binding.get("kind")?, enabled: binding.get("enabled")? })
    }).collect::<mlua::Result<Vec<_>>>()?;
    let security_classes: Table = result.get("security_classes")?;
    let security_classes = security_classes.pairs::<String, Table>().map(|entry| {
        let (class, systems) = entry?;
        Ok((class, systems.sequence_values::<String>().collect::<mlua::Result<Vec<_>>>()?))
    }).collect::<mlua::Result<std::collections::BTreeMap<_, _>>>()?;
    fn selected_id(value: String) -> Result<infinity_content::achievements::Id> {
        infinity_content::uuid_text::parse(&value, infinity_content::uuid_text::Case::Either).context("invalid compiled achievement UUID")
    }
    let selected: Table = result.get("settlements")?;
    let mut settlements = Vec::with_capacity(selected.raw_len());
    for selected in selected.sequence_values::<Table>() {
        let selected = selected?;
        let rewards: Table = selected.get("reward_ids")?;
        let reward_ids = rewards.sequence_values::<String>().map(|id| selected_id(id?)).collect::<Result<Vec<_>>>()?;
        settlements.push(SelectedSettlement {
            source: selected_id(selected.get("source")?)?,
            milestone: selected_id(selected.get("milestone")?)?,
            settlement: Settlement { points: selected.get("points")?, reward_ids },
        });
    }
    Definitions::from_compiled(catalogue, bindings, types, map, security_classes, matching)?
        .with_settlements(catalogue, settlements)
}
#[cfg(all(test, feature = "tests-lua"))] mod tests;
