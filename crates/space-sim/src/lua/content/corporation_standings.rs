//! Generation-compiled corporation standing policy. The existing closed Lua
//! content host owns execution and reload; this module validates its typed projection.
use mlua::{Lua, Value};
use serde::Deserialize;
use infinity_config::lua::LuaConfig;
use infinity_social::standings::policy::{Aggregation, Membership, Policy, Values};

pub(super) const NAMESPACE: &str = "corporation_standings";
pub(super) const COMPILER_IDENTITY: &str = "corporation-standings-v1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authored {
    version: String,
    minimum_membership_days: i64,
    membership: String,
    values: String,
    aggregation: String,
}

pub(super) fn compile(lua: &Lua, source: &[u8], bytes: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Policy> {
    let data: Authored = serde_json::from_slice(bytes).map_err(mlua::Error::external)?;
    if data.version != version { return Err(mlua::Error::runtime("corporation standings version mismatch")); }
    let input = lua.create_table()?;
    input.set("minimum_membership_days", data.minimum_membership_days)?;
    input.set("membership", data.membership)?;
    input.set("values", data.values)?;
    input.set("aggregation", data.aggregation)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...\nlocal exports = (function()\n{source}\nend)()\nreturn exports.Compile(input)");
    let result: Value = super::policy::run_closed(lua, &wrapper, config, (input,), None)?;
    let Value::Table(result) = result else { return Err(mlua::Error::runtime("corporation standings policy must return a table")); };
    let membership = match result.get::<String>("membership")?.as_str() {
        "current_continuous" => Membership::CurrentContinuous,
        _ => return Err(mlua::Error::runtime("unsupported standing membership policy")),
    };
    let values = match result.get::<String>("values")?.as_str() {
        "nonzero_raw" => Values::NonzeroRaw,
        _ => return Err(mlua::Error::runtime("unsupported standing values policy")),
    };
    let aggregation = match result.get::<String>("aggregation")?.as_str() {
        "arithmetic_mean" => Aggregation::ArithmeticMean,
        _ => return Err(mlua::Error::runtime("unsupported standing aggregation policy")),
    };
    let days = match result.get::<Value>("minimum_membership_days")? {
        Value::Integer(days) if days >= 0 => days,
        _ => return Err(mlua::Error::runtime("invalid standing membership duration")),
    };
    let minimum_membership_ticks = days.checked_mul(infinity_core::consts::FILETIME_DAY)
        .ok_or_else(|| mlua::Error::runtime("standing membership duration overflow"))?;
    Ok(Policy { membership, values, aggregation, minimum_membership_ticks })
}
