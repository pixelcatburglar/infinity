//! Immutable skyhook economic policy compiled by the shared content Registry.
//! Mirrors skyhook gateway orchestration and public window/link rules. Production
//! rates and capacities remain exclusively in the retained SDE resource package.
use infinity_config::lua::LuaConfig;
use mlua::{Lua, Value};
use serde::{Deserialize, Serialize};

pub(crate) const NAMESPACE: &str = "skyhooks";
pub(super) const COMPILER_IDENTITY: &str = "skyhook-economy-v1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub version: String,
    pub window_mean_seconds: i64,
    pub window_sigma_seconds: i64,
    pub window_duration_seconds: i64,
    pub window_announcement_seconds: i64,
    pub friendly_link_seconds: i64,
    pub hostile_link_seconds: i64,
    pub acquire_period_seconds: i64,
    pub acquire_fee_isk: i64,
    pub default_reinforce_hour: i32,
    pub default_tax: f64,
    pub default_standing: f64,
    pub quick_link_seconds: i64,
    pub orbit_min_clearance_m: f64,
    pub orbit_radius_fraction: f64,
    pub link_alert_delay_seconds: [i64; 2],
    pub friendly_alert_jumps: i64,
}

pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Policy> {
    let input: serde_json::Value = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let input = super::super::json::decode(lua, input, NAMESPACE, 0)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local policy = (function()\n{source}\nend)(); return policy.Compile(input)");
    let result = super::policy::run_closed(lua, &wrapper, config, (input,), None)?;
    let Value::Table(result) = result else { return Err(mlua::Error::runtime("invalid skyhook policy")); };
    for entry in result.clone().pairs::<String, Value>() {
        let (key, _) = entry?;
        if !matches!(key.as_str(), "version" | "window_mean_seconds" | "window_sigma_seconds"
            | "window_duration_seconds" | "window_announcement_seconds" | "friendly_link_seconds"
            | "hostile_link_seconds" | "acquire_period_seconds" | "acquire_fee_isk"
            | "default_reinforce_hour" | "default_tax" | "default_standing" | "quick_link_seconds"
            | "orbit_min_clearance_m" | "orbit_radius_fraction" | "link_alert_delay_seconds" | "friendly_alert_jumps") {
            return Err(mlua::Error::runtime("unknown compiled skyhook policy field"));
        }
    }
    let integer = |key: &str| match result.get::<Value>(key)? {
        Value::Integer(value) => Ok(value),
        _ => Err(mlua::Error::runtime(format!("skyhook policy {key} must be an integer"))),
    };
    let number = |key: &str| match result.get::<Value>(key)? {
        Value::Integer(value) => Ok(value as f64),
        Value::Number(value) => Ok(value),
        _ => Err(mlua::Error::runtime(format!("skyhook policy {key} must be a number"))),
    };
    let alerts: mlua::Table = result.get("link_alert_delay_seconds")?;
    let link_alert_delay_seconds = match (alerts.get::<Value>(1)?, alerts.get::<Value>(2)?, alerts.raw_len()) {
        (Value::Integer(first), Value::Integer(second), 2) => [first, second],
        _ => return Err(mlua::Error::runtime("skyhook link alert delays must contain two integers")),
    };
    let policy = Policy {
        version: super::string(&result, "version")?,
        window_mean_seconds: integer("window_mean_seconds")?,
        window_sigma_seconds: integer("window_sigma_seconds")?,
        window_duration_seconds: integer("window_duration_seconds")?,
        window_announcement_seconds: integer("window_announcement_seconds")?,
        friendly_link_seconds: integer("friendly_link_seconds")?,
        hostile_link_seconds: integer("hostile_link_seconds")?,
        acquire_period_seconds: integer("acquire_period_seconds")?,
        acquire_fee_isk: integer("acquire_fee_isk")?,
        default_reinforce_hour: i32::try_from(integer("default_reinforce_hour")?).map_err(mlua::Error::external)?,
        default_tax: number("default_tax")?,
        default_standing: number("default_standing")?,
        quick_link_seconds: integer("quick_link_seconds")?,
        orbit_min_clearance_m: number("orbit_min_clearance_m")?,
        orbit_radius_fraction: number("orbit_radius_fraction")?,
        link_alert_delay_seconds,
        friendly_alert_jumps: integer("friendly_alert_jumps")?,
    };
    validate(&policy, version)?;
    Ok(policy)
}
fn validate(policy: &Policy, version: &str) -> mlua::Result<()> {
    if policy.version != version || policy.window_mean_seconds <= 0 || policy.window_sigma_seconds <= 0
        || policy.window_duration_seconds <= 0 || policy.window_announcement_seconds < 0
        || policy.friendly_link_seconds <= 0 || policy.hostile_link_seconds < policy.friendly_link_seconds
        || policy.acquire_period_seconds <= 0 || policy.acquire_fee_isk < 0
        || !(0..24).contains(&policy.default_reinforce_hour)
        || !policy.default_tax.is_finite() || !(0.0..=1.0).contains(&policy.default_tax)
        || policy.quick_link_seconds <= 0
        || policy.link_alert_delay_seconds[0] <= 0 || policy.link_alert_delay_seconds[1] <= policy.link_alert_delay_seconds[0]
        || policy.friendly_alert_jumps < 0
        || !policy.orbit_min_clearance_m.is_finite() || policy.orbit_min_clearance_m <= 0.0
        || !policy.orbit_radius_fraction.is_finite() || policy.orbit_radius_fraction <= 0.0
        || !policy.default_standing.is_finite() || !(-10.0..=10.0).contains(&policy.default_standing) {
        return Err(mlua::Error::runtime("invalid skyhook policy bounds or version"));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained { authored: Vec<u8>, compiled: Policy }
pub(super) fn retained_data(lua: &Lua, source: &[u8], authored: Vec<u8>, version: &str, config: &LuaConfig) -> mlua::Result<Vec<u8>> {
    let compiled = compile(lua, source, &authored, version, config)?;
    serde_json::to_vec(&Retained { authored, compiled }).map_err(mlua::Error::external)
}
pub(super) fn rebuild(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Policy> {
    let retained: Retained = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let compiled = compile(lua, source, &retained.authored, version, config)?;
    if compiled != retained.compiled { return Err(mlua::Error::runtime("retained skyhook policy mismatch")); }
    Ok(compiled)
}
/// Restore authenticated compiled mechanical terms without executing Lua.
pub(crate) fn decode_retained(row: &super::pack::PackageData, config: &LuaConfig) -> anyhow::Result<Policy> {
    super::verify_row(row, config.data_file_limit_bytes)?;
    anyhow::ensure!(row.namespace == NAMESPACE, "invalid skyhook retained namespace");
    let retained: Retained = serde_json::from_slice(&row.data)?;
    validate(&retained.compiled, &row.version).map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(retained.compiled)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
