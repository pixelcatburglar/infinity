//! Immutable automatic ship-killmark eligibility policy compiled from authored
//! JSON by the closed Lua `Compile` operation. This package has no RPC or wire
//! protocol and does not perform settlement or access actor state.
use mlua::{Lua, Value};
use serde::Deserialize;
use infinity_config::lua::LuaConfig;

pub(crate) const NAMESPACE: &str = "auto_killmarks";
pub(super) const COMPILER_IDENTITY: &str = "auto-killmarks-v1";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definitions {
    pub version: String,
    pub excluded_victim_groups: Vec<i32>,
    pub require_distinct_positive_characters: bool,
    pub exclude_equal_positive_corporations: bool,
    pub origin: Origin,
    pub lifetime: Lifetime,
    pub increment: i64,
    pub at_limit: AtLimit,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Origin { Natural }
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Lifetime { DurableUntilRepackOrLoss }
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AtLimit { Preserve }

pub(super) fn validate(value: &Definitions, sde: Option<&infinity_sde::Sde>) -> mlua::Result<()> {
    let mut groups = std::collections::BTreeSet::new();
    if value.version.is_empty() || value.excluded_victim_groups.is_empty()
        || value.excluded_victim_groups.iter().any(|id| *id <= 0 || !groups.insert(*id))
        || !value.require_distinct_positive_characters || !value.exclude_equal_positive_corporations
        || value.increment != 1 {
        return Err(mlua::Error::runtime("invalid auto-killmarks definitions"));
    }
    if let Some(sde) = sde {
        if groups.iter().any(|id| sde.types.group(*id).is_none_or(|group| group.category_id != Some(infinity_core::consts::CATEGORY_SHIP))) {
            return Err(mlua::Error::runtime("unknown auto-killmarks victim ship group"));
        }
    }
    Ok(())
}

pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig, sde: Option<&infinity_sde::Sde>) -> mlua::Result<Definitions> {
    let authored: Definitions = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    validate(&authored, None)?;
    if authored.version != version { return Err(mlua::Error::runtime("auto-killmarks version mismatch")); }
    let input = lua.create_table()?;
    input.set("authored", super::super::json::decode(lua, serde_json::from_slice(data).map_err(mlua::Error::external)?, "authored", 0)?)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!(r#"local input = ...
        local exports = (function()
{source}
        end)()
        if type(exports) ~= 'table' or type(exports.Compile) ~= 'function' then error('invalid auto-killmarks exports') end
        for key in pairs(exports) do if key ~= 'Compile' then error('unknown auto-killmarks export') end end
        return exports.Compile(input)
    "#);
    let value = super::policy::run_closed(lua, &wrapper, config, (input,), None)?;
    let Value::Table(result) = value else { return Err(mlua::Error::runtime("auto-killmarks Compile must return a table")); };
    let fields = ["version", "excluded_victim_groups", "require_distinct_positive_characters", "exclude_equal_positive_corporations", "origin", "lifetime", "increment", "at_limit"];
    let mut count = 0;
    for pair in result.clone().pairs::<Value, Value>() {
        let (key, _) = pair?;
        let Value::String(key) = key else { return Err(mlua::Error::runtime("invalid auto-killmarks field")); };
        if !fields.contains(&key.to_str()?.as_ref()) { return Err(mlua::Error::runtime("unknown auto-killmarks field")); }
        count += 1;
    }
    let Value::Table(groups) = result.get::<Value>("excluded_victim_groups")? else { return Err(mlua::Error::runtime("invalid auto-killmarks groups")); };
    let mut output = vec![None; authored.excluded_victim_groups.len()];
    for pair in groups.pairs::<Value, Value>() {
        let (Value::Integer(index), Value::Integer(group)) = pair? else { return Err(mlua::Error::runtime("invalid auto-killmarks group")); };
        let slot = usize::try_from(index).ok().and_then(|i| i.checked_sub(1)).and_then(|i| output.get_mut(i))
            .ok_or_else(|| mlua::Error::runtime("invalid auto-killmarks group index"))?;
        *slot = i32::try_from(group).ok();
    }
    let string_matches = |name: &str, expected: &str| -> mlua::Result<bool> {
        Ok(matches!(result.get::<Value>(name)?, Value::String(value) if value.to_str()?.as_ref() == expected))
    };
    if count != fields.len() || output.iter().copied().ne(authored.excluded_victim_groups.iter().copied().map(Some))
        || !string_matches("version", &authored.version)? || !string_matches("origin", "natural")?
        || !string_matches("lifetime", "durable_until_repack_or_loss")? || !string_matches("at_limit", "preserve")?
        || !matches!(result.get::<Value>("increment")?, Value::Integer(1))
        || !matches!(result.get::<Value>("require_distinct_positive_characters")?, Value::Boolean(true))
        || !matches!(result.get::<Value>("exclude_equal_positive_corporations")?, Value::Boolean(true)) {
        return Err(mlua::Error::runtime("compiled auto-killmarks policy differs from authored data"));
    }
    validate(&authored, sde)?;
    Ok(authored)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
