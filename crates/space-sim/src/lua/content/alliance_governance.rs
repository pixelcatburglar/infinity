//! Typed organization policy compiled by the authored alliance governance package.
//! JSON supplies fees and durations; Lua selects voting and succession policies.
//! Consumers pin outside transactions; authorization and all settlement stay in Rust.
use mlua::{Lua, Value};
use serde::Deserialize;
use infinity_config::lua::LuaConfig;
use infinity_core::consts::FILETIME_DAY;
use infinity_core::isk::IskAmount;
use infinity_social::alliances::policy::{Policy, Succession, Voting};

pub(super) const NAMESPACE: &str = "alliance_governance";
pub(super) const COMPILER_IDENTITY: &str = "alliance-governance-v1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authored {
    version: String,
    creation_fee_isk: i64,
    maintenance_fee_isk: i64,
    maintenance_creditor: String,
    period_days: i64,
    grace_days: i64,
    voting: String,
    succession: String,
    ceo_share_percent: i64,
    action_window_days: i64,
}


pub(super) fn compile(lua: &Lua, source: &[u8], bytes: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Policy> {
    let data: Authored = serde_json::from_slice(bytes).map_err(mlua::Error::external)?;
    if data.version != version { return Err(mlua::Error::runtime("organization policy version mismatch")); }
    let input = lua.create_table()?;
    input.set("creation_fee_isk", data.creation_fee_isk)?;
    input.set("maintenance_fee_isk", data.maintenance_fee_isk)?;
    input.set("maintenance_creditor", data.maintenance_creditor)?;
    input.set("period_days", data.period_days)?;
    input.set("grace_days", data.grace_days)?;
    input.set("voting", data.voting)?;
    input.set("succession", data.succession)?;
    input.set("ceo_share_percent", data.ceo_share_percent)?;
    input.set("action_window_days", data.action_window_days)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...\nlocal exports = (function()\n{source}\nend)()\nreturn exports.Compile(input)");
    let result: Value = super::policy::run_closed(lua, &wrapper, config, (input,), None)?;
    let Value::Table(result) = result else { return Err(mlua::Error::runtime("organization policy must return a table")); };
    let integer = |key: &str| -> mlua::Result<i64> {
        match result.get::<Value>(key)? { Value::Integer(value) => Ok(value), _ => Err(mlua::Error::runtime(format!("invalid organization policy {key}"))) }
    };
    let ticks = |key: &str, allow_zero: bool| -> mlua::Result<i64> {
        let days = integer(key)?;
        if days < 0 || (!allow_zero && days == 0) { return Err(mlua::Error::runtime("invalid organization duration")); }
        days.checked_mul(FILETIME_DAY).ok_or_else(|| mlua::Error::runtime("organization duration overflow"))
    };
    let fee = |key: &str| -> mlua::Result<IskAmount> {
        let value = integer(key)?;
        if value < 0 { return Err(mlua::Error::runtime("negative organization fee")); }
        IskAmount::from_whole_isk(i128::from(value)).ok_or_else(|| mlua::Error::runtime("organization fee overflow"))
    };
    let voting: String = result.get("voting")?;
    let succession: String = result.get("succession")?;
    let maintenance_creditor: String = result.get("maintenance_creditor")?;
    let maintenance_creditor = match maintenance_creditor.as_str() {
        "scc" => infinity_core::consts::OWNER_SCC,
        _ => return Err(mlua::Error::runtime("unsupported maintenance creditor")),
    };
    let voting = match voting.as_str() {
        "one_member_strict_majority" => Voting::OneMemberStrictMajority,
        _ => return Err(mlua::Error::runtime("unsupported organization voting policy")),
    };
    let succession = match succession.as_str() {
        "retain_or_oldest_continuous_member" => Succession::RetainOrOldestContinuousMember,
        _ => return Err(mlua::Error::runtime("unsupported organization succession policy")),
    };
    let ceo_share_percent = integer("ceo_share_percent")?;
    if !(1..=100).contains(&ceo_share_percent) { return Err(mlua::Error::runtime("invalid CEO share threshold")); }
    Ok(Policy {
        maintenance_creditor,
        voting, succession,
        creation_fee: fee("creation_fee_isk")?, maintenance_fee: fee("maintenance_fee_isk")?,
        period_ticks: ticks("period_days", false)?, grace_ticks: ticks("grace_days", true)?,
        ceo_share_percent, action_window_ticks: ticks("action_window_days", false)?,
    })
}
