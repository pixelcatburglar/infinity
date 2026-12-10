//! Frozen workforce configuration policy, compiled from authored Lua and JSON.
//! Mirrors workforce mode/source limits; topology, authority and capacity remain
//! in the Rust network kernel. Retained packages authenticate the compiled terms.
use infinity_config::lua::LuaConfig;
use mlua::{Lua, Value};
use serde::{Deserialize, Serialize};

pub(crate) const NAMESPACE: &str = "workforce";
pub(super) const COMPILER_IDENTITY: &str = "workforce-policy-v1";
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy { pub version: String, pub max_import_sources: i64 }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained { authored: Vec<u8>, compiled: Policy }
fn validate(policy: &Policy, version: &str) -> mlua::Result<()> {
    if policy.version != version || version.is_empty() || policy.max_import_sources <= 0 {
        return Err(mlua::Error::runtime("invalid workforce policy version or source limit"));
    }
    Ok(())
}
pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Policy> {
    let input = super::super::json::decode(lua, serde_json::from_slice(data).map_err(mlua::Error::external)?, NAMESPACE, 0)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local policy = (function()\n{source}\nend)(); return policy.Compile(input)");
    let Value::Table(result) = super::policy::run_closed(lua, &wrapper, config, (input,), None)? else { return Err(mlua::Error::runtime("invalid workforce policy")); };
    for pair in result.clone().pairs::<String, Value>() {
        if !matches!(pair?.0.as_str(), "version" | "max_import_sources") { return Err(mlua::Error::runtime("unknown workforce policy field")); }
    }
    let Value::Integer(max_import_sources) = result.get::<Value>("max_import_sources")? else { return Err(mlua::Error::runtime("workforce source limit must be an integer")); };
    let policy = Policy { version: super::string(&result, "version")?, max_import_sources };
    validate(&policy, version)?;
    Ok(policy)
}
pub(super) fn retained_data(lua: &Lua, source: &[u8], authored: Vec<u8>, version: &str, config: &LuaConfig) -> mlua::Result<Vec<u8>> {
    let compiled = compile(lua, source, &authored, version, config)?;
    serde_json::to_vec(&Retained { authored, compiled }).map_err(mlua::Error::external)
}
pub(super) fn rebuild(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Policy> {
    let retained: Retained = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let compiled = compile(lua, source, &retained.authored, version, config)?;
    if compiled != retained.compiled { return Err(mlua::Error::runtime("retained workforce policy mismatch")); }
    Ok(compiled)
}
pub(crate) fn decode_retained(row: &super::pack::PackageData, config: &LuaConfig) -> anyhow::Result<Policy> {
    super::verify_row(row, config.data_file_limit_bytes)?;
    anyhow::ensure!(row.namespace == NAMESPACE, "invalid workforce retained namespace");
    let retained: Retained = serde_json::from_slice(&row.data)?;
    validate(&retained.compiled, &row.version).map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(retained.compiled)
}
