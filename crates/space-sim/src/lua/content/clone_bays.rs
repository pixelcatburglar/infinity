//! Typed ship clone bay policy compiled from the `ship_clone_bays` content
//! package. The authored scalar values live in
//! `lua/content/ship_clone_bays/data/policy.json`; the package `policy.lua`
//! normalizes them when a generation builds and `messages.lua` carries the
//! player-visible refusal catalogue. Runtime use is Rust only; invitation,
//! installation and arrival consumers execute these values mechanically.
use std::collections::BTreeMap;
use mlua::{Lua, Table, Value};
use serde::Deserialize;
use infinity_core::consts::FILETIME_SECOND;
use infinity_core::isk::IskAmount;
use infinity_config::lua::LuaConfig;
use super::policy;

pub(super) const NAMESPACE: &str = "ship_clone_bays";

/// Keys of the generation-pinned player-visible refusal catalogue.
pub(crate) const INVITE: &str = "invite";
pub(crate) const STALE: &str = "stale";
pub(crate) const CAPACITY: &str = "capacity";
pub(crate) const FUNDS: &str = "funds";
const REQUIRED_MESSAGES: &[&str] = &[INVITE, STALE, CAPACITY, FUNDS];

/// Who receives the installation fee, named by authored policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Payee { InvitingCaptain }

/// Fixed tactical recloner policy compiled with the enclosing content package.
pub(crate) struct ReclonerPolicy {
    fuel_hold_order: [i32; 2],
}
impl ReclonerPolicy {
    pub(crate) fn fuel_hold_order(&self) -> &[i32] { &self.fuel_hold_order }
}

pub(crate) struct Policy {
    installation_fee: IskAmount,
    installation_payee: Payee,
    invitation_ticks: i64,
    landing_meters: f64,
    recloner: Option<ReclonerPolicy>,
    messages: BTreeMap<String, String>,
}
impl Policy {
    /// Exact fee charged for installing an empty clone on a carrier ship.
    pub(crate) fn installation_fee(&self) -> IskAmount { self.installation_fee }
    /// The party the installing character's fee is credited to.
    pub(crate) fn installation_payee(&self) -> Payee { self.installation_payee }
    /// FILETIME ticks a pending installation offer stays open.
    pub(crate) fn invitation_ticks(&self) -> i64 { self.invitation_ticks }
    /// Surface gap in meters between the carrier hull and the landing capsule.
    pub(crate) fn landing_meters(&self) -> f64 { self.landing_meters }
    pub(crate) fn recloner(&self) -> Option<&ReclonerPolicy> { self.recloner.as_ref() }
    /// One player-visible refusal text pinned with this generation.
    pub(crate) fn message(&self, key: &str) -> Option<&str> { self.messages.get(key).map(String::as_str) }
}

/// Serialized retained payload: the authored policy document, the message
/// catalogue source and its captured texts.
#[derive(serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RetainedData {
    pub(super) authored: Vec<u8>,
    pub(super) messages_source: Vec<u8>,
    pub(super) messages: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authored {
    version: String,
    source: String,
    installation_fee_isk: i64,
    installation_payee: String,
    invitation_seconds: i64,
    landing_meters: f64,
    #[serde(default)]
    recloner: Option<AuthoredRecloner>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthoredRecloner {
    selection: String,
    tie_break: String,
    fuel_hold_order: Vec<String>,
    break_on_successful_action: bool,
}

fn authored(bytes: &[u8], version: &str) -> mlua::Result<Authored> {
    let authored: Authored = serde_json::from_slice(bytes).map_err(mlua::Error::external)?;
    if authored.version != version || authored.source.is_empty()
        || authored.installation_fee_isk < 0
        || authored.invitation_seconds <= 0 || authored.invitation_seconds > i64::MAX / FILETIME_SECOND
        || !authored.landing_meters.is_finite() || authored.landing_meters < 0.0 {
        return Err(mlua::Error::runtime("invalid clone bay policy data"));
    }
    Ok(authored)
}

fn field(table: &Table, key: &str) -> mlua::Result<Value> {
    match table.get::<Value>(key)? {
        Value::Nil => Err(mlua::Error::runtime(format!("missing clone bay field {key}"))),
        value => Ok(value),
    }
}

fn integer(table: &Table, key: &str) -> mlua::Result<i64> {
    match field(table, key)? {
        Value::Integer(value) => Ok(value),
        _ => Err(mlua::Error::runtime(format!("clone bay field {key} must be an integer"))),
    }
}

fn decode(value: Value, messages: BTreeMap<String, String>) -> mlua::Result<Policy> {
    let Value::Table(table) = value else { return Err(mlua::Error::runtime("clone bay policy must be a table")); };
    const KEYS: &[&str] = &["installation_fee_isk", "installation_payee", "invitation_ticks", "landing_meters", "recloner"];
    for pair in table.clone().pairs::<String, Value>() {
        let (key, _) = pair?;
        if !KEYS.contains(&key.as_str()) {
            return Err(mlua::Error::runtime(format!("unknown clone bay field {key}")));
        }
    }
    let installation_fee = IskAmount::from_whole_isk(i128::from(integer(&table, "installation_fee_isk")?))
        .filter(|fee| !fee.is_negative())
        .ok_or_else(|| mlua::Error::runtime("invalid clone bay installation fee"))?;
    let installation_payee = match field(&table, "installation_payee")? {
        Value::String(value) if value.to_str()?.as_ref() == "inviting_captain" => Payee::InvitingCaptain,
        _ => return Err(mlua::Error::runtime("unknown clone bay payee")),
    };
    let invitation_ticks = integer(&table, "invitation_ticks")?;
    if invitation_ticks <= 0 { return Err(mlua::Error::runtime("invalid clone bay invitation duration")); }
    let landing_meters = match field(&table, "landing_meters")? {
        Value::Integer(value) => value as f64,
        Value::Number(value) => value,
        _ => return Err(mlua::Error::runtime("clone bay landing distance must be a number")),
    };
    if !landing_meters.is_finite() || landing_meters < 0.0 {
        return Err(mlua::Error::runtime("invalid clone bay landing distance"));
    }
    let recloner = match table.get::<Value>("recloner")? {
        Value::Nil => None,
        Value::Table(value) => {
            let selection: String = value.get("selection")?;
            let tie_break: String = value.get("tie_break")?;
            let order: Vec<String> = value.get("fuel_hold_order")?;
            let break_on_successful_action: bool = value.get("break_on_successful_action")?;
            if selection != "nearest" || tie_break != "carrier_module"
                || order != ["fleet_hangar", "cargo"] || !break_on_successful_action {
                return Err(mlua::Error::runtime("invalid recloner policy"));
            }
            Some(ReclonerPolicy { fuel_hold_order: [infinity_core::consts::FLAG_FLEET_HANGAR, infinity_core::consts::FLAG_CARGO] })
        }
        _ => return Err(mlua::Error::runtime("invalid recloner policy")),
    };
    Ok(Policy { installation_fee, installation_payee, invitation_ticks, landing_meters, recloner, messages })
}

/// Runs the authored closed `Compile`; the Lua source decides the policy
/// normalization and Rust validates the typed result at the boundary.
pub(super) fn compile(lua: &Lua, source: &[u8], authored: &[u8], version: &str, messages: BTreeMap<String, String>, config: &LuaConfig) -> mlua::Result<Policy> {
    let authored = self::authored(authored, version)?;
    if !REQUIRED_MESSAGES.iter().all(|key| messages.get(*key).is_some_and(|value| !value.is_empty())) {
        return Err(mlua::Error::runtime("missing clone bay refusal text"));
    }
    let input = lua.create_table()?;
    let data = lua.create_table()?;
    data.set("installation_fee_isk", authored.installation_fee_isk)?;
    data.set("installation_payee", authored.installation_payee.as_str())?;
    data.set("invitation_seconds", authored.invitation_seconds)?;
    data.set("landing_meters", authored.landing_meters)?;
    if let Some(recloner) = &authored.recloner {
        let value = lua.create_table()?;
        value.set("selection", recloner.selection.as_str())?;
        value.set("tie_break", recloner.tie_break.as_str())?;
        value.set("fuel_hold_order", lua.create_sequence_from(recloner.fuel_hold_order.iter().map(String::as_str))?)?;
        value.set("break_on_successful_action", recloner.break_on_successful_action)?;
        data.set("recloner", value)?;
    }
    input.set("authored", data)?;
    input.set("ticks_per_second", FILETIME_SECOND)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!(r#"local input = ...
        local exports = (function()
{source}
        end)()
        if type(exports) ~= 'table' or type(exports.Compile) ~= 'function' then error('invalid clone bay exports') end
        for key in pairs(exports) do if key ~= 'Compile' then error('unknown clone bay export') end end
        return exports.Compile(input)
    "#);
    let policy = decode(policy::run_closed(lua, &wrapper, config, (input,), None)?, messages)?;
    if authored.recloner.is_some() != policy.recloner.is_some() {
        return Err(mlua::Error::runtime("recloner policy was not compiled"));
    }
    Ok(policy)
}

/// Serialized retained payload built once at registration; recompiling the
/// kept authored bytes reproduces the same policy deterministically.
pub(super) fn retained_data(authored: &[u8], messages_source: &[u8], messages: &BTreeMap<String, String>) -> mlua::Result<Vec<u8>> {
    serde_json::to_vec(&RetainedData { authored: authored.to_vec(), messages_source: messages_source.to_vec(), messages: messages.clone() }).map_err(mlua::Error::external)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
