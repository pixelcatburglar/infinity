//! Immutable ordinary ship-loss physical policy compiled from authored JSON by
//! the closed Lua `Compile` operation: per-unit independent drop probability,
//! the absolute debris lifetime, drop exclusions and the unpiloted
//! void-only/no-bounty and permanently-destroyed valuation rules. This package
//! has no RPC or wire protocol and never runs during a hit, tick or loss.

use mlua::{Lua, Value};
use serde::Deserialize;
use infinity_config::lua::LuaConfig;

pub const NAMESPACE: &str = "ship_loss";
pub(super) const COMPILER_IDENTITY: &str = "ship-loss-policy-v1";

/// Approved drop rule: every remaining physical unit draws independently.
pub(crate) const DROP_PROBABILITY: f64 = 0.5;
/// Approved debris lifetime: 7200 seconds absolute from first lethal.
pub(crate) const DEBRIS_LIFETIME_SECONDS: i64 = 7200;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Drop {
    pub mode: DropMode,
    pub probability: f64,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DropMode { PerUnit }

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Excluded {
    pub rig_slots: bool,
    pub subsystem_slots: bool,
    pub non_tradable: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Priority { Escape, Recovery }

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Unpiloted {
    pub insurance: InsuranceRule,
    pub bounty: BountyRule,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InsuranceRule { VoidOnly }
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BountyRule { None }
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BountyValue { PermanentlyDestroyedOnly }

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definitions {
    pub version: String,
    pub drop: Drop,
    pub debris_lifetime_seconds: i64,
    pub excluded: Excluded,
    pub priority: Vec<Priority>,
    pub unpiloted: Unpiloted,
    pub bounty_value: BountyValue,
}

impl Definitions {
    /// The approved residual-unit drop chance carried by this policy.
    pub(crate) fn drop_probability(&self) -> f64 { self.drop.probability }
    /// The approved absolute debris lifetime in seconds from first lethal.
    pub(crate) fn debris_lifetime_seconds(&self) -> i64 { self.debris_lifetime_seconds }
}

pub(super) fn validate(value: &Definitions, _sde: Option<&infinity_sde::Sde>) -> mlua::Result<()> {
    if value.version.is_empty()
        || value.drop.mode != DropMode::PerUnit
        || value.drop.probability != DROP_PROBABILITY
        || value.debris_lifetime_seconds != DEBRIS_LIFETIME_SECONDS
        || !value.excluded.rig_slots || !value.excluded.subsystem_slots || !value.excluded.non_tradable
        || value.priority != [Priority::Escape, Priority::Recovery]
        || value.unpiloted.insurance != InsuranceRule::VoidOnly
        || value.unpiloted.bounty != BountyRule::None
        || value.bounty_value != BountyValue::PermanentlyDestroyedOnly {
        return Err(mlua::Error::runtime("invalid ship-loss policy definitions"));
    }
    Ok(())
}

fn field<'a>(table: &'a mlua::Table, name: &str) -> mlua::Result<mlua::Table> {
    match table.get::<Value>(name)? {
        Value::Table(inner) => Ok(inner),
        _ => Err(mlua::Error::runtime("invalid ship-loss compiled section")),
    }
}

fn string_matches(table: &mlua::Table, name: &str, expected: &str) -> mlua::Result<bool> {
    Ok(matches!(table.get::<Value>(name)?, Value::String(value) if value.to_str()?.as_ref() == expected))
}

pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig, sde: Option<&infinity_sde::Sde>) -> mlua::Result<Definitions> {
    let authored: Definitions = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    validate(&authored, None)?;
    if authored.version != version { return Err(mlua::Error::runtime("ship-loss version mismatch")); }
    let input = lua.create_table()?;
    input.set("authored", super::super::json::decode(lua, serde_json::from_slice(data).map_err(mlua::Error::external)?, "authored", 0)?)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!(r#"local input = ...
        local exports = (function()
{source}
        end)()
        if type(exports) ~= 'table' or type(exports.Compile) ~= 'function' then error('invalid ship-loss exports') end
        for key in pairs(exports) do if key ~= 'Compile' then error('unknown ship-loss export') end end
        return exports.Compile(input)
    "#);
    let value = super::policy::run_closed(lua, &wrapper, config, (input,), None)?;
    let Value::Table(result) = value else { return Err(mlua::Error::runtime("ship-loss Compile must return a table")); };
    let fields = ["version", "drop", "debris_lifetime_seconds", "excluded", "priority", "unpiloted", "bounty_value"];
    let mut count = 0;
    for pair in result.clone().pairs::<Value, Value>() {
        let (key, _) = pair?;
        let Value::String(key) = key else { return Err(mlua::Error::runtime("invalid ship-loss field")); };
        if !fields.contains(&key.to_str()?.as_ref()) { return Err(mlua::Error::runtime("unknown ship-loss field")); }
        count += 1;
    }
    if count != fields.len() { return Err(mlua::Error::runtime("compiled ship-loss policy is incomplete")); }
    let drop = field(&result, "drop")?;
    let excluded = field(&result, "excluded")?;
    let unpiloted = field(&result, "unpiloted")?;
    let Value::Table(priority) = result.get::<Value>("priority")? else { return Err(mlua::Error::runtime("invalid ship-loss priority")); };
    if !matches!(result.get::<Value>("debris_lifetime_seconds")?, Value::Integer(DEBRIS_LIFETIME_SECONDS))
        || !string_matches(&result, "version", &authored.version)?
        || !string_matches(&result, "bounty_value", "permanently_destroyed_only")?
        || !string_matches(&drop, "mode", "per_unit")?
        || !matches!(drop.get::<Value>("probability")?, Value::Number(p) if p == DROP_PROBABILITY)
        || !matches!(excluded.get::<Value>("rig_slots")?, Value::Boolean(true))
        || !matches!(excluded.get::<Value>("subsystem_slots")?, Value::Boolean(true))
        || !matches!(excluded.get::<Value>("non_tradable")?, Value::Boolean(true))
        || !string_matches(&unpiloted, "insurance", "void_only")?
        || !string_matches(&unpiloted, "bounty", "none")?
        || !matches!(priority.get::<Value>(1)?, Value::String(s) if s.to_str()?.as_ref() == "escape")
        || !matches!(priority.get::<Value>(2)?, Value::String(s) if s.to_str()?.as_ref() == "recovery")
        || priority.pairs::<Value, Value>().count() != 2 {
        return Err(mlua::Error::runtime("compiled ship-loss policy differs from authored data"));
    }
    validate(&authored, sde)?;
    Ok(authored)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
