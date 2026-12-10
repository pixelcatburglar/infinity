//! Versioned immutable sovereignty resource content compiled at Registry build.
//! Mirrors resource planet/star gateway consumers. Inputs are the startup SDE,
//! retained verbatim with the Lua selector; there is no runtime SQL or second cache.
use mlua::{Lua, Table};
use infinity_config::lua::LuaConfig;
use infinity_core::hash::sha256_hex;
use infinity_sde::sov_resources::Resources;
use serde::{Deserialize, Serialize};

pub(crate) const NAMESPACE: &str = "sov_infrastructure";
pub(super) const COMPILER_IDENTITY: &str = "sov-resources-v1";
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definitions { pub resources: Resources, pub major: u32, pub minor: u32, pub patch: u32, pub digest: String }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained { dataset: Vec<u8>, compiled: Definitions }
#[derive(Serialize)]
struct RetainedRef<'a> { dataset: &'a [u8], compiled: &'a Definitions }

impl Definitions {
    pub(crate) fn package_version(&self) -> String { format!("{}.{}.{}/{}", self.major, self.minor, self.patch, self.digest) }
}
pub(super) fn select(lua: &Lua, source: &[u8], config: &LuaConfig, current: &str, requested: &str, historical: bool) -> mlua::Result<String> {
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local current, requested, historical = ...; local policy = (function()\n{source}\nend)(); return policy.SelectVersion(current, requested, historical)");
    match super::policy::run_closed(lua, &wrapper, config, (current, requested, historical), None)? {
        mlua::Value::String(value) => {
            let value = value.to_str()?.to_string();
            if !["current", "retained", "unchanged"].contains(&value.as_str()) { return Err(mlua::Error::runtime("invalid resource version selection")); }
            Ok(value)
        }
        _ => Err(mlua::Error::runtime("invalid resource version selection")),
    }
}
pub(super) fn compile(lua: &Lua, source: &[u8], dataset: &[u8], config: &LuaConfig) -> mlua::Result<Definitions> {
    let input = std::str::from_utf8(dataset).map_err(mlua::Error::external)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local policy = (function()\n{source}\nend)(); if type(policy.Compile) ~= 'function' or type(policy.SelectVersion) ~= 'function' then error('missing resource policy operation') end; return policy.Compile(input)");
    let table: Table = match super::policy::run_closed(lua, &wrapper, config, (input,), None)? {
        mlua::Value::Table(table) => table,
        _ => return Err(mlua::Error::runtime("invalid resource compilation")),
    };
    let selected: String = table.get("resources")?;
    let resources: Resources = serde_json::from_str(&selected).map_err(mlua::Error::external)?;
    resources.validate().map_err(mlua::Error::external)?;
    // Content may select a version, but cannot alter the authoritative SDE facts.
    if selected.as_bytes() != dataset { return Err(mlua::Error::runtime("resource content changed SDE facts")); }
    let part = |name| match table.get::<mlua::Value>(name)? {
        mlua::Value::Integer(value) => u32::try_from(value).map_err(mlua::Error::external),
        _ => Err(mlua::Error::runtime("resource version component must be an integer")),
    };
    Ok(Definitions { resources, major: part("major")?, minor: part("minor")?, patch: part("patch")?, digest: sha256_hex(dataset) })
}
pub(super) fn retained_data(dataset: &[u8], compiled: &Definitions) -> mlua::Result<Vec<u8>> {
    serde_json::to_vec(&RetainedRef { dataset, compiled }).map_err(mlua::Error::external)
}
pub(super) fn rebuild(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Definitions> {
    let retained: Retained = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let compiled = compile(lua, source, &retained.dataset, config)?;
    if compiled != retained.compiled || version != compiled.package_version() {
        return Err(mlua::Error::runtime("retained resource identity mismatch"));
    }
    Ok(compiled)
}

/// Read the authenticated frozen projection when executable content is disabled.
/// This preserves the published SDE facts and version, never today's disk data.
pub(crate) fn decode_retained(row: &super::pack::PackageData, config: &LuaConfig) -> anyhow::Result<Definitions> {
    super::verify_row(row, config.data_file_limit_bytes)?;
    anyhow::ensure!(row.namespace == NAMESPACE, "invalid retained resource namespace");
    let retained: Retained = serde_json::from_slice(&row.data)?;
    retained.compiled.resources.validate()?;
    anyhow::ensure!(serde_json::to_vec(&retained.compiled.resources)? == retained.dataset
        && sha256_hex(&retained.dataset) == retained.compiled.digest
        && retained.compiled.package_version() == row.version, "retained resource identity mismatch");
    Ok(retained.compiled)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
