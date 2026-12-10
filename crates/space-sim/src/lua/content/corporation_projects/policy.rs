//! Pure retained corporation-project policy execution outside every domain lock.
//! Mirrors goal configuration matching; Lua owns method availability and predicates.
//! Facts are typed authoritative projections; plans cannot pay, credit or select recipients.
use mlua::{Lua, UserData, UserDataMethods, Value};
use infinity_config::lua::LuaConfig;
use infinity_service::call::{CallError, db_err};
use super::{Definitions, model::{Draft, Expiry, Fact, Limit, MethodConfig, Multiplier, Predicate, Timestamp}};
use crate::lua::content::{PinnedPolicy, policy::run_closed};
/// The client corporation form publishes exactly sixteen methods.
pub(super) const METHOD_COUNT: usize = 16;
#[derive(Clone, Debug)]
pub(crate) struct CreatePlan { pub enabled: bool, pub valid: bool, pub per_action_cap: Option<u64> }
#[derive(Clone, Debug)]
pub(crate) struct MatchPlan { pub matched: bool, pub include_implants: bool }
#[derive(Clone)]
struct Input { enabled: bool, cap: Option<u64>, implants: bool, scalar: Option<String>, minimum: String, maximum: String, scalar_allowed: bool, deadline: Option<Timestamp>, now: Option<Timestamp>, minimum_lifetime: i64, maximum_years: i64, predicate: Option<Predicate>, fact: Option<Fact> }
impl UserData for Input {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("enabled", |_, s, ()| Ok(s.enabled));
        methods.add_method("cap", |_, s, ()| Ok(s.cap.map(|n| n.to_string())));
        methods.add_method("include_implants", |_, s, ()| Ok(s.implants));
        methods.add_method("scalar", |_, s, ()| Ok((s.scalar.clone(), s.minimum.clone(), s.maximum.clone())));
        methods.add_method("date", |_, s, ()| Ok((s.now.map(|d| d.seconds), s.now.map(|d| d.nanos), s.deadline.map(|d| d.seconds), s.deadline.map(|d| d.nanos), s.minimum_lifetime, s.maximum_years)));
        methods.add_method("scalar_allowed", |_, s, ()| Ok(s.scalar_allowed));
        methods.add_method("predicate", |lua, s, ()| {
            fn encode(lua: &Lua, p: &Predicate, fact: &Fact) -> mlua::Result<mlua::Table> {
                let out = lua.create_table()?;
                match p {
                    Predicate::Any(value) => { out.set("kind", "any")?; out.set("value", *value)?; }
                    Predicate::Equal(field, value) => {
                        out.set("kind", "equal")?; out.set("expected", value.to_string())?;
                        let actual = lua.create_table()?;
                        if let Some(values) = fact.fields.get(field) { for (i, value) in values.iter().enumerate() { actual.raw_set(i + 1, value.to_string())?; } }
                        out.set("actual", actual)?;
                    }
                    Predicate::All(children) | Predicate::OneOf(children) => {
                        out.set("kind", if matches!(p, Predicate::All(_)) { "all" } else { "one" })?;
                        let list = lua.create_table()?;
                        for (i, child) in children.iter().enumerate() { list.raw_set(i + 1, encode(lua, child, fact)?)?; }
                        out.set("children", list)?;
                    }
                }
                Ok(out)
            }
            encode(lua, s.predicate.as_ref().ok_or_else(invalid)?, s.fact.as_ref().ok_or_else(invalid)?)
        });
    }
}
fn invalid() -> mlua::Error { mlua::Error::runtime("invalid corporation-project policy") }
fn run(lua: &Lua, source: &[u8], config: &LuaConfig, operation: Option<&str>, input: Option<Input>) -> mlua::Result<Value> {
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local operation, input = ...\nlocal exports = (function()\n{source}\nend)()\nif type(exports) ~= 'table' or type(exports.Create) ~= 'function' or type(exports.Match) ~= 'function' then error('invalid project exports') end\nfor key in pairs(exports) do if key ~= 'Create' and key ~= 'Match' then error('unknown project export') end end\nif operation == nil then return true end\nreturn exports[operation](input)");
    let input = input.map(|v| lua.create_userdata(v)).transpose()?;
    run_closed(lua, &wrapper, config, (operation, input), None)
}
pub(in crate::lua::content) fn validate(lua: &Lua, source: &[u8], config: &LuaConfig) -> mlua::Result<()> {
    if matches!(run(lua, source, config, None, None)?, Value::Boolean(true)) { Ok(()) } else { Err(invalid()) }
}
fn input(definitions: &Definitions, configuration: &MethodConfig) -> Result<Input, CallError> {
    let method = definitions.methods.iter().find(|m| m.method == configuration.method && m.wire_fields.contains(&configuration.wire_field))
        .ok_or_else(|| db_err(anyhow::anyhow!("method missing from retained project policy")))?;
    Ok(Input { enabled: method.enabled, cap: None, implants: configuration.include_implants, scalar: None,
        minimum: definitions.scalar_min_bits.to_string(), maximum: definitions.scalar_max_bits.to_string(),
        scalar_allowed: definitions.scalar_methods.contains(&configuration.method), deadline: None, now: None,
        minimum_lifetime: definitions.minimum_lifetime_seconds, maximum_years: definitions.maximum_lifetime_years, predicate: None, fact: None })
}
fn invoke(pin: &PinnedPolicy, operation: &str, input: Input) -> Result<mlua::Table, CallError> {
    let Value::Table(table) = run(&pin.registry.lua, &pin.package.row.source, &pin.package.config, Some(operation), Some(input)).map_err(db_err)? else { return Err(db_err(invalid())); };
    Ok(table)
}
pub(crate) fn prepare_create(pin: &PinnedPolicy, draft: &Draft, at: i64) -> Result<CreatePlan, CallError> {
    prepare(pin, draft, Some(at))
}
pub(crate) fn prepare_existing(pin: &PinnedPolicy, draft: &Draft) -> Result<CreatePlan, CallError> {
    prepare(pin, draft, None)
}
fn prepare(pin: &PinnedPolicy, draft: &Draft, at: Option<i64>) -> Result<CreatePlan, CallError> {
    let definitions = pin.corporation_projects().ok_or_else(|| db_err(invalid()))?;
    let mut input = input(definitions, &draft.configuration)?;
    input.now = at.map(|at| { let (seconds, nanos) = infinity_core::time::unix_parts_from_filetime(at); Timestamp { seconds, nanos } });
    input.deadline = match draft.expiry { Some(Expiry::At(value)) => Some(value), _ => None };
    input.cap = match draft.coverage { Some(Limit::Limited(value)) => Some(value), _ => None };
    input.scalar = match &draft.multiplier { Some(Multiplier::Scalar(s)) => Some(s.bits.to_string()), _ => None };
    let cap = input.cap;
    let table = invoke(pin, "Create", input)?;
    let enabled = table.get("enabled").map_err(db_err)?;
    let returned: Option<String> = table.get("cap").map_err(db_err)?;
    if returned != cap.map(|n| n.to_string()) { return Err(db_err(invalid())); }
    Ok(CreatePlan { enabled, valid: table.get("valid").map_err(db_err)?, per_action_cap: cap })
}
pub(crate) fn prepare_match(pin: &PinnedPolicy, configuration: &MethodConfig, fact: &Fact) -> Result<MatchPlan, CallError> {
    let definitions = pin.corporation_projects().ok_or_else(|| db_err(invalid()))?;
    let mut input = input(definitions, configuration)?;
    input.enabled &= configuration.method == fact.method;
    input.predicate = Some(configuration.predicate.clone()); input.fact = Some(fact.clone());
    let table = invoke(pin, "Match", input)?;
    Ok(MatchPlan { matched: table.get("matched").map_err(db_err)?, include_implants: table.get("include_implants").map_err(db_err)? })
}
#[cfg(all(test, feature = "tests-social"))]
mod tests;
