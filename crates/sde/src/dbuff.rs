//! Immutable command-burst modifier collections loaded once at startup.
//! Mirrors the client's `dbuff/collections` storage (`dbuff/storage.py`) and
//! the `dbuff/common/registry.py` modifier applier: each collection carries one
//! shared dogma operation, an aggregate mode that folds competing sources, and
//! four real selector arrays (item, location, location-group and
//! location-required-skill) applied to the receiving item anchor. The raw rows
//! have no domain field; compiled rows use the `itemID` domain so the existing
//! `modifier_applies` selector resolves the receiver anchor through `source`.
//! Rows come from `sde_native.dbuffcollections`; source application, expiry and
//! per-collection aggregation live in the space and fit layers, and display or
//! developer metadata is not stored.
use std::collections::HashMap;
use anyhow::{bail, ensure, Context};
use serde::Deserialize;
use crate::rows::dbuff as dao;
use infinity_core::consts::dogma::operations::*;

/// Schema of the authored binding this process compiled.
pub const BINDING_SCHEMA: &str = "industrial-invulnerability-bindings-v1";
/// Product revision of the approved −50/−100 binding, distinct from captured provenance.
pub const BINDING_REVISION: &str = "panic-postpercent-100";

/// Borrowed identity of the compiled binding: schema, revision, authored bytes
/// and the deterministic digest of the resolved selector rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingIdentity {
    pub schema: &'static str,
    pub revision: &'static str,
    pub authored_sha256: String,
    pub resolved_sha256: String,
}


/// How the competing source values of one collection fold, from the raw
/// `aggregateMode` (`dbuff/common/aggregators.py`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DbuffAggregate { Maximum, Minimum }

/// One compiled selector row of a collection. The operand is the runtime
/// source's pulse scalar, so `modifier.modifying` stays zero.
pub struct DbuffModifier { pub modifier: crate::dogma::Modifier }

/// One immutable dbuff collection.
pub struct DbuffCollection {
    pub aggregate: DbuffAggregate,
    pub modifiers: Vec<DbuffModifier>,
}

/// One compiled collection plus, when startup replaced it, the native row it
/// superseded. `get` returns the replacement; native stays private.
struct Entry {
    native: DbuffCollection,
    effective: Option<DbuffCollection>,
}

#[derive(Default)]
pub struct Dbuffs {
    collections: HashMap<i32, Entry>,
    /// Borrowed identity of the startup binding, when one compiled. Production
    /// package retention compares this; tests never read it through `get`.
    binding: Option<BindingIdentity>,
    authored: &'static [u8],
}

impl Dbuffs {
    /// The effective collection: the startup replacement when one compiled,
    /// otherwise the native row. Signature stays one lookup.
    pub fn get(&self, id: i32) -> Option<&DbuffCollection> {
        self.collections.get(&id).map(|entry| entry.effective.as_ref().unwrap_or(&entry.native))
    }

    pub fn binding_identity(&self) -> Option<&BindingIdentity> { self.binding.as_ref() }
    /// The static authored binding. Registration serializes this borrow into
    /// the package row; startup does not copy the twelve selected collections.
    pub fn authored_binding_bytes(&self) -> &'static [u8] { self.authored }

    /// Compile the server-authored industrial-invulnerability replacements
    /// once, after types and dogma are loaded and before `Sde` is published.
    pub fn bind_server_policy(&mut self, types: &super::types::Types, dogma: &super::dogma::Dogma) -> anyhow::Result<()> {
        server_bindings::bind(self, types, dogma, self.authored)
    }

    pub(super) fn install_effective(&mut self, id: i32, collection: DbuffCollection, identity: BindingIdentity) {
        if let Some(entry) = self.collections.get_mut(&id) {
            entry.effective = Some(collection);
        } else {
            self.collections.insert(id, Entry { native: collection, effective: None });
        }
        self.binding = Some(identity);
    }

    pub fn from_rows(rows: Vec<dao::Row>, authored: &'static [u8]) -> anyhow::Result<Self> {
        let mut collections = HashMap::with_capacity(rows.len());
        for row in rows {
            let (id, collection) = compile_row(&row)?;
            ensure!(collections.insert(id, Entry { native: collection, effective: None }).is_none(), "duplicate dbuff collection");
        }
        Ok(Self { collections, binding: None, authored })
    }
}


/// One native or authored collection row, compiled by the same selector path.
fn compile_row(row: &dao::Row) -> anyhow::Result<(i32, DbuffCollection)> {
    let key = row.key.as_deref().context("dbuff collection key missing")?;
    let raw: RawCollection = serde_json::from_str(&row.data).context("invalid dbuff collection")?;
    compile_collection(key, raw)
}

/// Compile one raw collection. Native load and the startup expansion share
/// this; callers supply already-expanded selector rows, never a second engine.
pub(super) fn compile_collection(key: &str, raw: RawCollection) -> anyhow::Result<(i32, DbuffCollection)> {
    let id = i32::try_from(raw.key).context("dbuff collection id out of range")?;
    ensure!(id > 0 && key.parse::<i64>() == Ok(raw.key), "dbuff collection key mismatch");
    let aggregate = match raw.aggregate_mode.as_str() {
        "Maximum" => DbuffAggregate::Maximum,
        "Minimum" => DbuffAggregate::Minimum,
        _ => bail!("invalid dbuff collection aggregate mode"),
    };
    let op = operation(&raw.operation_name).context("invalid dbuff collection operation")?;
    let mut modifiers = Vec::new();
    for m in raw.item_modifiers { modifiers.push(selector("ItemModifier", op, m.attribute, None, None)?); }
    for m in raw.location_modifiers { modifiers.push(selector("LocationModifier", op, m.attribute, None, None)?); }
    for m in raw.location_group_modifiers { modifiers.push(selector("LocationGroupModifier", op, m.attribute, Some(m.group), None)?); }
    for m in raw.location_required_skill_modifiers { modifiers.push(selector("LocationRequiredSkillModifier", op, m.attribute, None, Some(m.skill))?); }
    Ok((id, DbuffCollection { aggregate, modifiers }))
}

/// Client `dbuff/storage.py` OPERATION_IDS_BY_NAME mapped onto the shared fit
/// operation constants; any name outside the table is refused.
fn operation(name: &str) -> Option<i32> {
    Some(match name {
        "PreAssignment" => OP_PRE_ASSIGN,
        "PreMul" => OP_PRE_MUL,
        "PreDiv" => OP_PRE_DIV,
        "ModAdd" => OP_MOD_ADD,
        "ModSub" => OP_MOD_SUB,
        "PostMul" => OP_POST_MUL,
        "PostDiv" => OP_POST_DIV,
        "PostPercent" => OP_POST_PERCENT,
        "PostAssignment" => OP_POST_ASSIGN,
        _ => return None,
    })
}

/// `func` is the client dogma modifier class (`dogma/effects/modifiers.py`).
fn selector(func: &'static str, op: i32, attribute: i64, group: Option<i64>, skill: Option<i64>) -> anyhow::Result<DbuffModifier> {
    let modified = i32::try_from(attribute).context("dbuff modifier attribute out of range")?;
    ensure!(modified > 0, "dbuff modifier attribute invalid");
    let group = group.map(i32::try_from).transpose().context("dbuff modifier group out of range")?;
    ensure!(group.is_none_or(|id| id > 0), "dbuff modifier group invalid");
    let skill = skill.map(i32::try_from).transpose().context("dbuff modifier skill out of range")?;
    ensure!(skill.is_none_or(|id| id > 0), "dbuff modifier skill invalid");
    Ok(DbuffModifier { modifier: crate::dogma::Modifier {
        func: func.to_string(), domain: "itemID".to_string(), op, modified,
        modifying: 0, group, skill, target_category: None }})
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawCollection {
    #[serde(rename = "_key")]
    pub(super) key: i64,
    pub(super) aggregate_mode: String,
    pub(super) operation_name: String,
    #[serde(default)]
    pub(super) item_modifiers: Vec<RawAttribute>,
    #[serde(default)]
    pub(super) location_modifiers: Vec<RawAttribute>,
    #[serde(default)]
    pub(super) location_group_modifiers: Vec<RawGroupAttribute>,
    #[serde(default)]
    pub(super) location_required_skill_modifiers: Vec<RawSkillAttribute>,
}
#[derive(Clone, Deserialize)]
pub(super) struct RawAttribute { #[serde(rename = "dogmaAttributeID")] pub(super) attribute: i64 }
#[derive(Clone, Deserialize)]
pub(super) struct RawGroupAttribute { #[serde(rename = "groupID")] pub(super) group: i64, #[serde(rename = "dogmaAttributeID")] pub(super) attribute: i64 }
#[derive(Clone, Deserialize)]
pub(super) struct RawSkillAttribute { #[serde(rename = "skillID")] pub(super) skill: i64, #[serde(rename = "dogmaAttributeID")] pub(super) attribute: i64 }


/// Deterministic TEXT hashed into the startup binding's `resolved_sha256`.
/// Retained verification rebuilds the same text from its owned 3/58 rows.
pub fn resolved_text<'a>(id: i32, aggregate: u8, rows: impl ExactSizeIterator<Item = (&'a str, i32, i32, Option<i32>, Option<i32>)>) -> String {
    let mut text = format!("{id}:{aggregate}:{}", rows.len());
    for (func, op, modified, group, skill) in rows {
        text.push_str(&format!("|{func}:{op}:{modified}:{group:?}:{skill:?}"));
    }
    text.push('\n');
    text
}
mod server_bindings;
#[cfg(test)] mod tests;
