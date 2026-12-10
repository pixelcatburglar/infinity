//! Immutable corporation-project catalogue and protocol matcher normalization.
//! Uses goal contribution descriptors and server-authored policy JSON; no SQL.
//! The package describes content only; receipts, eligibility and payment are Rust services.
pub(crate) mod model;
pub(crate) mod policy;
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use mlua::Lua;
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use model::{Filter, Method, MethodConfig, Predicate};
use infinity_config::lua::LuaConfig;
pub(crate) const NAMESPACE: &str = "corporation_projects";
pub(super) const COMPILER_IDENTITY: &str = "corporation-projects-v1";
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MethodDefinition {
    pub method: Method, pub wire_fields: Vec<String>, pub enabled: bool,
    pub source: String, pub filters: BTreeMap<String, Filter>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definitions {
    pub version: String, pub source: String, pub methods: Vec<MethodDefinition>,
    pub scalar_min_bits: u64, pub scalar_max_bits: u64,
    pub minimum_lifetime_seconds: i64, pub maximum_lifetime_years: i64,
    pub scalar_methods: Vec<Method>,
}
pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Definitions> {
    let definitions: Definitions = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    if definitions.minimum_lifetime_seconds < 0 || !(1..=9999).contains(&definitions.maximum_lifetime_years)
        || definitions.scalar_min_bits > definitions.scalar_max_bits
    {
        return Err(mlua::Error::runtime("invalid project policy bounds"));
    }
    if definitions.version != version || definitions.source.is_empty() || definitions.methods.len() != policy::METHOD_COUNT {
        return Err(mlua::Error::runtime("invalid corporation-project catalogue"));
    }
    let mut methods = std::collections::BTreeSet::new();
    let mut fields = std::collections::BTreeSet::new();
    let descriptor = crate::gateway::message::message("eve_public.goal.ContributionConfiguration")
        .ok_or_else(|| mlua::Error::runtime("missing contribution descriptor"))?;
    for definition in &definitions.methods {
        if !methods.insert(definition.method) || definition.source.is_empty() || definition.wire_fields.is_empty() {
            return Err(mlua::Error::runtime("invalid contribution method"));
        }
        for field in &definition.wire_fields {
            if !fields.insert(field) || descriptor.get_field_by_name(field).is_none() {
                return Err(mlua::Error::runtime("invalid contribution field"));
            }
        }
    }
    policy::validate(lua, source, config)?;
    Ok(definitions)
}
/// Decode only the documented UI method vocabulary, preserving original config bytes.
pub(crate) fn decode_configuration(message: &DynamicMessage, definitions: &Definitions) -> anyhow::Result<MethodConfig> {
    use prost::Message;
    let mut selected = message.fields();
    let (field, value) = selected.next().ok_or_else(|| anyhow::anyhow!("missing contribution method"))?;
    anyhow::ensure!(selected.next().is_none(), "multiple contribution methods");
    let definition = definitions.methods.iter().find(|m| m.wire_fields.iter().any(|f| f == field.name()))
        .ok_or_else(|| anyhow::anyhow!("unsupported contribution method"))?;
    let Value::Message(value) = value else { anyhow::bail!("invalid contribution configuration") };
    let predicate = decode_predicate(value, definition, None)?;
    let include_implants = value.get_field_by_name("include_implants").and_then(|v| v.as_bool()).unwrap_or(false);
    Ok(MethodConfig { method: definition.method, wire_field: field.name().to_owned(), predicate, include_implants, wire: message.encode_to_vec() })
}
fn decode_predicate(message: &DynamicMessage, definition: &MethodDefinition, inherited: Option<Filter>) -> anyhow::Result<Predicate> {
    let mut predicates = Vec::new();
    for field in message.descriptor().fields() {
        // InstallManufacturingJob retains the superseded manufactured_type field
        // beside the current item_type matcher (goalMessengerUtil.py:513-530).
        if matches!(field.kind(), prost_reflect::Kind::Message(_)) && !field.is_list()
            && field.containing_oneof().is_none() && field.name() != "manufactured_type"
        {
            anyhow::ensure!(message.has_field(&field), "missing contribution matcher {}", field.name());
        }
    }
    for oneof in message.descriptor().oneofs() {
        anyhow::ensure!(oneof.fields().any(|f| message.has_field(&f)), "missing contribution matcher selection");
    }
    for (field, value) in message.fields() {
        if field.name() == "include_implants" { continue; }
        let filter = definition.filters.get(field.name()).copied().or(inherited);
        let predicate = match value {
            Value::Message(child) => decode_predicate(child, definition, filter)?,
            Value::List(children) => {
                let mut alternatives = Vec::with_capacity(children.len());
                for child in children {
                    let Value::Message(child) = child else { anyhow::bail!("invalid matcher list") };
                    alternatives.push(decode_predicate(child, definition, filter)?);
                }
                Predicate::OneOf(alternatives)
            }
            Value::Bool(value) => match field.name() {
                "match_any_character" => Predicate::All(vec![Predicate::Any(*value), Predicate::Equal(Filter::OwnerKind, 0)]),
                "match_any_corporation" => Predicate::All(vec![Predicate::Any(*value), Predicate::Equal(Filter::OwnerKind, 1)]),
                "character" if message.descriptor().name() == "OwnerType" => Predicate::All(vec![Predicate::Any(*value), Predicate::Equal(Filter::OwnerKind, 0)]),
                "corporation" if message.descriptor().name() == "OwnerType" => Predicate::All(vec![Predicate::Any(*value), Predicate::Equal(Filter::OwnerKind, 1)]),
                "pvp" => Predicate::All(vec![Predicate::Any(*value), Predicate::Equal(Filter::Conflict, 1)]),
                "pve" => Predicate::All(vec![Predicate::Any(*value), Predicate::Equal(Filter::Conflict, 0)]),
                _ if field.name() == "any" || field.name() == "all" || field.name().starts_with("free_") => Predicate::Any(*value),
                _ => anyhow::bail!("unknown matcher boolean"),
            },
            Value::U32(id) => Predicate::Equal(filter.ok_or_else(|| anyhow::anyhow!("unknown matcher identifier"))?, i64::from(*id)),
            Value::U64(id) => Predicate::Equal(filter.ok_or_else(|| anyhow::anyhow!("unknown matcher identifier"))?, i64::try_from(*id)?),
            _ => anyhow::bail!("unsupported matcher value"),
        };
        predicates.push(predicate);
    }
    anyhow::ensure!(!predicates.is_empty() || definition.method == Method::Manual, "empty contribution matcher");
    Ok(Predicate::All(predicates))
}
