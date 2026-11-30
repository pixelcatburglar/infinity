//! Typed, immutable fields-and-deployables policy compiled at registration.
//! The closed `Compile` operation in `content/fields_deployables/policy.lua`
//! maps the authored probe payload routing in `data/policy.json` onto the
//! definitions the interdiction probe launcher consumes; the original dogma
//! radius, duration and capacity values are read from the SDE at capture and
//! are never copied into content. A retained package recompiles its kept
//! authored bytes, so probe semantics never depend on load order.

use std::collections::BTreeMap;
use mlua::{Lua, Table, Value};
use serde::Deserialize;
use infinity_core::consts::dogma::ATTR_MAX_VELOCITY;
use infinity_config::lua::LuaConfig;
use super::policy;
pub(crate) mod tractor;
mod cyno;

/// Registration namespace of the fields-and-deployables package.
pub(crate) const NAMESPACE: &str = "fields_deployables";

/// The payload family one probe charge executes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PayloadFamily {
    /// A stationary warp-disruption field centred on the probe ball.
    WarpField,
    /// One delayed stasis-web pulse landed through the shared dbuff collection.
    StasisPulse,
}

/// The compiled probe payload policy plus its lifecycle capability.
#[derive(Debug)]
pub(crate) struct Definitions {
    /// Probe charge group to payload family, in authored order.
    families: BTreeMap<i32, PayloadFamily>,
    /// The dbuff collection every stasis pulse lands on its receivers.
    stasis_collection_id: i32,
    /// Retained manual Anchor/Lift extension rule. Probe-only packages leave this absent.
    extensions: Option<ExtensionRule>,
    /// Retained Mobile Homes depot rules; absent when the lifecycle capability is.
    depot: Option<DepotPolicy>,
    ordinary: Option<OrdinaryPolicy>,
    tractors: BTreeMap<i32, tractor::TargetFamily>,
    cynos: std::collections::BTreeSet<i32>,
}

/// Server policy for decay extension. Reads, refusals, automatic phases and hits do not qualify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExtensionRule {
    pub manual: bool,
}

/// Authored depot rules inside the lifecycle capability: natural expiry
/// destroys the complete cargo subtree (no dice roll, no can), any surviving
/// ejected can lives a fixed two hours, and the durable expiry renews only on
/// the owner's successful view or actual mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DepotPolicy {
    /// An expired depot destroys its complete cargo subtree with it.
    pub expiry_destroy_all: bool,
    /// Lifetime in seconds of an ejected-cargo can (7200: the approved two hours).
    pub can_lifetime_seconds: i64,
    /// The only qualifying renewal interaction.
    pub renewal: DepotRenewal,
}

/// Which owner interaction renews the depot's durable expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DepotRenewal {
    /// The owner's successful open/view or an actual successful cargo or refit mutation.
    OwnerViewOrActualMutation,
}

/// Ordinary roots and optional secure-container deployment policy. Cargo
/// interactions never renew these deadlines; secure Anchor/Lift does.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrdinaryPolicy {
    pub jetcan_lifetime_seconds: i64,
    pub create_cooldown_seconds: i64,
    pub physical_expiry_utc_hour: i64,
    pub secure: Option<SecureContainerPolicy>,
}

impl OrdinaryPolicy {
    /// FILETIME's epoch is UTC midnight, so Euclidean days retain exact ticks.
    pub(crate) fn physical_deadline(self, now: i64) -> Option<i64> {
        use infinity_core::consts::{FILETIME_DAY, FILETIME_HOUR};
        let boundary = now.div_euclid(FILETIME_DAY).checked_mul(FILETIME_DAY)?
            .checked_add(self.physical_expiry_utc_hour.checked_mul(FILETIME_HOUR)?)?;
        if boundary > now { Some(boundary) } else { boundary.checked_add(FILETIME_DAY) }
    }
}

/// Authored secure-container values not supplied by static type attributes.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SecureContainerPolicy {
    pub lifetime_seconds: i64,
    pub max_security: f64,
}

impl SecureContainerPolicy {
    fn valid(self) -> bool {
        self.lifetime_seconds > 0 && self.lifetime_seconds <= i64::MAX / infinity_core::consts::FILETIME_SECOND
            && self.max_security.is_finite() && (-1.0..=1.0).contains(&self.max_security)
    }
}

impl Definitions {
    /// The compiled family for one probe charge group.
    pub(crate) fn payload_family(&self, group: i32) -> Option<PayloadFamily> {
        self.families.get(&group).copied()
    }
    /// The validated stasis collection identifier.
    pub(crate) fn stasis_collection_id(&self) -> i32 { self.stasis_collection_id }
    /// Whether this exact package materialized a lifecycle capability.
    pub(crate) fn lifecycle(&self) -> bool { self.extensions.is_some() }
    /// The retained manual extension rule, when this package published one.
    pub(crate) fn extensions(&self) -> Option<ExtensionRule> { self.extensions }
    /// The authored depot rules, when this package published them.
    pub(crate) fn depot(&self) -> Option<DepotPolicy> { self.depot }
    pub(crate) fn ordinary(&self) -> Option<OrdinaryPolicy> { self.ordinary }
    pub(crate) fn tractor(&self, type_id: i32) -> Option<tractor::TargetFamily> { self.tractors.get(&type_id).copied() }
    pub(crate) fn cyno(&self, type_id: i32) -> bool { self.cynos.contains(&type_id) }
}

/// Authored JSON identity and routing values; gameplay numbers stay in the SDE.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authored {
    version: String,
    source: String,
    payloads: BTreeMap<String, String>,
    stasis_collection_id: i64,
    #[serde(default)]
    tractors: BTreeMap<String, String>,
    #[serde(default)]
    tractor_rules: Option<serde_json::Value>,
    #[serde(default)]
    lifecycle: Option<LifecycleAuthored>,
    #[serde(default)]
    cynos: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LifecycleAuthored { supported: bool, interaction_extensions: bool, qualifying: String, depot: Option<DepotAuthored>, ordinary: Option<OrdinaryPolicy> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DepotAuthored { expiry_destroy_all: bool, can_lifetime_seconds: i64, renewal: String }

fn authored(bytes: &[u8]) -> mlua::Result<Authored> {
    let authored: Authored = serde_json::from_slice(bytes).map_err(mlua::Error::external)?;
    let lifecycle_ok = match &authored.lifecycle {
        Some(row) => row.supported && row.interaction_extensions && row.qualifying == "manual_anchor_lift"
            && row.depot.as_ref().is_none_or(|depot| depot.expiry_destroy_all && depot.can_lifetime_seconds > 0 && !depot.renewal.is_empty())
            && row.ordinary.is_none_or(|rule| rule.jetcan_lifetime_seconds > 0 && rule.create_cooldown_seconds > 0
                && (0..24).contains(&rule.physical_expiry_utc_hour) && rule.secure.is_none_or(SecureContainerPolicy::valid)),
        None => authored.version == "1",
    };
    if authored.version.is_empty() || authored.source.is_empty() || authored.payloads.is_empty()
        || authored.payloads.keys().any(|group| group.parse::<i64>().ok().is_none_or(|id| id <= 0))
        || authored.payloads.values().any(|family| !matches!(family.as_str(), "warp_field" | "stasis_pulse"))
        || authored.stasis_collection_id <= 0 || !lifecycle_ok || (authored.version != "1" && authored.lifecycle.is_none()) {
        return Err(mlua::Error::runtime("invalid fields-deployables policy data"));
    }
    if authored.version == "3-space-cargo" && authored.lifecycle.as_ref().is_none_or(|row| row.ordinary.is_none()) {
        return Err(mlua::Error::runtime("invalid fields-deployables policy data"));
    }
    if matches!(authored.version.as_str(), "5-secure-containers" | "6-mobile-cynos" | "7-mobile-inhibitors")
        && authored.lifecycle.as_ref().and_then(|row| row.ordinary).and_then(|ordinary| ordinary.secure).is_none() {
        return Err(mlua::Error::runtime("secure container policy is required"));
    }
    Ok(authored)
}

fn keys(table: &Table, allowed: &[&str]) -> mlua::Result<()> {
    for pair in table.clone().pairs::<String, Value>() {
        let (key, _) = pair?;
        if !allowed.contains(&key.as_str()) {
            return Err(mlua::Error::runtime(format!("unknown fields-deployables field {key}")));
        }
    }
    Ok(())
}

fn field(table: &Table, key: &str) -> mlua::Result<Value> {
    match table.get::<Value>(key)? {
        Value::Nil => Err(mlua::Error::runtime(format!("missing fields-deployables field {key}"))),
        value => Ok(value),
    }
}

fn integer_at(table: &Table, key: &str) -> mlua::Result<i64> {
    match field(table, key)? {
        Value::Integer(value) => Ok(value),
        _ => Err(mlua::Error::runtime(format!("fields-deployables field {key} must be an integer"))),
    }
}

fn table_at(table: &Table, key: &str) -> mlua::Result<Table> {
    match field(table, key)? {
        Value::Table(value) => Ok(value),
        _ => Err(mlua::Error::runtime(format!("fields-deployables field {key} must be a table"))),
    }
}

fn definitions(value: Value) -> mlua::Result<Definitions> {
    let Value::Table(result) = value else {
        return Err(mlua::Error::runtime("fields-deployables Compile must return a table"));
    };
    keys(&result, &["payloads", "stasis_collection_id", "lifecycle", "tractors", "tractor_rules", "cynos"])?;
    let payloads = table_at(&result, "payloads")?;
    let mut families = BTreeMap::new();
    for pair in payloads.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let (Value::Integer(group), Value::String(family)) = (key, value) else {
            return Err(mlua::Error::runtime("invalid fields-deployables payload routing"));
        };
        let Ok(group) = i32::try_from(group) else {
            return Err(mlua::Error::runtime("invalid fields-deployables payload routing"));
        };
        if group <= 0 || families.contains_key(&group) {
            return Err(mlua::Error::runtime("invalid fields-deployables payload routing"));
        }
        let family = match family.to_str()?.as_ref() {
            "warp_field" => PayloadFamily::WarpField,
            "stasis_pulse" => PayloadFamily::StasisPulse,
            _ => return Err(mlua::Error::runtime("unknown fields-deployables payload family")),
        };
        families.insert(group, family);
    }
    if families.is_empty() {
        return Err(mlua::Error::runtime("fields-deployables payload routing must not be empty"));
    }
    let collection = integer_at(&result, "stasis_collection_id")?;
    let stasis_collection_id = i32::try_from(collection).ok().filter(|id| *id > 0)
        .ok_or_else(|| mlua::Error::runtime("invalid fields-deployables stasis collection"))?;
    let (extensions, depot, ordinary) = match result.get::<Value>("lifecycle")? {
        Value::Nil => (None, None, None),
        Value::Table(table) => {
            keys(&table, &["supported", "interaction_extensions", "qualifying", "depot", "ordinary"])?;
            let qualifying = match field(&table, "qualifying")? { Value::String(text) => text.to_str()?.to_string(), _ => return Err(mlua::Error::runtime("invalid fields-deployables lifecycle capability")) };
            if field(&table, "supported")? != Value::Boolean(true) || field(&table, "interaction_extensions")? != Value::Boolean(true) || qualifying != "manual_anchor_lift" {
                return Err(mlua::Error::runtime("invalid fields-deployables lifecycle capability"));
            }
            let depot = match table.get::<Value>("depot")? {
                Value::Nil => None,
                Value::Table(depot_table) => {
                    keys(&depot_table, &["expiry_destroy_all", "can_lifetime_seconds", "renewal"])?;
                    let Value::Boolean(expiry_destroy_all) = field(&depot_table, "expiry_destroy_all")? else {
                        return Err(mlua::Error::runtime("invalid fields-deployables depot policy"));
                    };
                    let can_seconds = integer_at(&depot_table, "can_lifetime_seconds")?;
                    if !expiry_destroy_all || can_seconds <= 0 { return Err(mlua::Error::runtime("invalid fields-deployables depot policy")); }
                    let renewal = match field(&depot_table, "renewal")? {
                        Value::String(text) => match text.to_str()?.as_ref() {
                            "owner_view_or_actual_mutation" => DepotRenewal::OwnerViewOrActualMutation,
                            _ => return Err(mlua::Error::runtime("invalid fields-deployables depot policy")),
                        },
                        _ => return Err(mlua::Error::runtime("invalid fields-deployables depot policy")),
                    };
                    Some(DepotPolicy { expiry_destroy_all, can_lifetime_seconds: can_seconds, renewal })
                }
                _ => return Err(mlua::Error::runtime("invalid fields-deployables depot policy")),
            };
            let ordinary = match table.get::<Value>("ordinary")? {
                Value::Nil => None,
                Value::Table(rule) => {
                    keys(&rule, &["jetcan_lifetime_seconds", "create_cooldown_seconds", "physical_expiry_utc_hour", "secure"])?;
                    let secure = match rule.get::<Value>("secure")? {
                        Value::Nil => None,
                        Value::Table(table) => {
                            keys(&table, &["lifetime_seconds", "max_security"])?;
                            let max_security = match field(&table, "max_security")? {
                                Value::Number(value) => value,
                                Value::Integer(value) => value as f64,
                                _ => return Err(mlua::Error::runtime("invalid secure container security ceiling")),
                            };
                            let policy = SecureContainerPolicy { lifetime_seconds: integer_at(&table, "lifetime_seconds")?, max_security };
                            if !policy.valid() { return Err(mlua::Error::runtime("invalid secure container policy")); }
                            Some(policy)
                        }
                        _ => return Err(mlua::Error::runtime("invalid secure container policy")),
                    };
                    let rule = OrdinaryPolicy {
                        jetcan_lifetime_seconds: integer_at(&rule, "jetcan_lifetime_seconds")?,
                        create_cooldown_seconds: integer_at(&rule, "create_cooldown_seconds")?,
                        physical_expiry_utc_hour: integer_at(&rule, "physical_expiry_utc_hour")?,
                        secure,
                    };
                    if rule.jetcan_lifetime_seconds <= 0 || rule.create_cooldown_seconds <= 0
                        || !(0..24).contains(&rule.physical_expiry_utc_hour) {
                        return Err(mlua::Error::runtime("invalid ordinary container policy"));
                    }
                    Some(rule)
                }
                _ => return Err(mlua::Error::runtime("invalid ordinary container policy")),
            };
            (Some(ExtensionRule { manual: true }), depot, ordinary)
        }
        _ => return Err(mlua::Error::runtime("invalid fields-deployables lifecycle capability")),
    };
    let tractors = tractor::compile(&result)?;
    let cynos = cyno::compile(&result)?;
    Ok(Definitions { families, stasis_collection_id, extensions, depot, ordinary, tractors, cynos })
}

/// Finite structural invariants plus the referenced-data checks the SDE can
/// answer: every routed charge group exists, and the stasis collection is the
/// real Minimum/PostPercent web on `maxVelocity`. Retained packages keep
/// their references (`sde` is `None`) exactly like the other compilers.
pub(super) fn validate(definitions: &Definitions, sde: Option<&infinity_sde::Sde>) -> mlua::Result<()> {
    let Some(sde) = sde else { return Ok(()) };
    if definitions.families.keys().any(|group| sde.types.group(*group).is_none()) {
        return Err(mlua::Error::runtime("unknown fields-deployables charge group"));
    }
    let collection = sde.dbuffs.get(definitions.stasis_collection_id)
        .ok_or_else(|| mlua::Error::runtime("unknown fields-deployables stasis collection"))?;
    let exact = collection.modifiers.len() == 1
        && collection.modifiers[0].modifier.op == infinity_core::consts::dogma::operations::OP_POST_PERCENT
        && collection.modifiers[0].modifier.modified == ATTR_MAX_VELOCITY;
    if collection.aggregate != infinity_sde::dbuff::DbuffAggregate::Minimum || !exact {
        return Err(mlua::Error::runtime("invalid fields-deployables stasis collection"));
    }
    Ok(())
}

/// Runs the authored closed `Compile`; the Lua source decides the routing, Rust
/// only validates the typed result. `sde` enables reference validation.
pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], config: &LuaConfig, sde: Option<&infinity_sde::Sde>) -> mlua::Result<Definitions> {
    // Structural validation of the authored bytes runs before the closed call.
    let authored = authored(data)?;
    let input = lua.create_table()?;
    input.set("authored", super::super::json::decode(lua, serde_json::from_slice(data).map_err(mlua::Error::external)?, "authored", 0)?)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!(r#"local input = ...
        local exports = (function()
{source}
        end)()
        if type(exports) ~= 'table' or type(exports.Compile) ~= 'function' then error('invalid fields-deployables exports') end
        for key in pairs(exports) do if key ~= 'Compile' then error('unknown fields-deployables export') end end
        return exports.Compile(input)
    "#);
    let definitions = definitions(policy::run_closed(lua, &wrapper, config, (input,), None)?)?;
    if authored.version == "3-space-cargo" && definitions.ordinary().is_none() {
        return Err(mlua::Error::runtime("ordinary container policy is required"));
    }
    if matches!(authored.version.as_str(), "4-automatic-tractors" | "5-secure-containers" | "6-mobile-cynos" | "7-mobile-inhibitors") && (authored.tractor_rules.is_none() || definitions.tractors.is_empty() || authored.tractors.len() != definitions.tractors.len()
        || definitions.depot().is_none() || definitions.ordinary().is_none()) {
        return Err(mlua::Error::runtime("automatic tractor policy is required"));
    }
    if matches!(authored.version.as_str(), "5-secure-containers" | "6-mobile-cynos" | "7-mobile-inhibitors") && definitions.ordinary().and_then(|ordinary| ordinary.secure).is_none() {
        return Err(mlua::Error::runtime("secure container policy is required"));
    }
    if authored.cynos.len() != definitions.cynos.len()
        || (matches!(authored.version.as_str(), "6-mobile-cynos" | "7-mobile-inhibitors") && definitions.cynos.is_empty()) {
        return Err(mlua::Error::runtime("mobile beacon policy is required"));
    }
    validate(&definitions, sde)?;
    Ok(definitions)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
