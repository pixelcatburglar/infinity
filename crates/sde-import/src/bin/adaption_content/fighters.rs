//! Read-only decoder for the original fighter SQLite caches.
//! Reads `cache(key TEXT, value TEXT, time FLOAT)` and parses JSON only.
//! Python and pickle are never executed. Every native field the client storage
//! declares is validated and preserved; the six original classes are reported
//! from the type groups supplied by the caller, and carrier publication keeps
//! only LIGHT, SUPPORT and HEAVY. Ability-to-effect resolution, dogma operand
//! closure and runtime policy stay with the server, not this decoder.

use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::{collections::BTreeMap, path::Path};

use super::input;

pub(super) const FAMILY: &str = "fighterabilities";
const ABILITIES: &str = "fighterabilities.static";
const BY_TYPE: &str = "fighterabilitiesbytype.static";
const SOURCE_RESOURCE: &str = "fighterabilities+fighterabilitiesbytype";
/// The current client caches hold this many ability definitions and mapped types.
const ABILITY_COUNT: usize = 36;
const TYPE_COUNT: usize = 97;
/// Client `fighters/__init__.py` target modes.
const TARGET_MODES: [&str; 3] = ["untargeted", "itemTargeted", "pointTargeted"];
/// Client `fighters/storages.py` slot names, in ability-slot order.
const SLOTS: [&str; 3] = ["abilitySlot0", "abilitySlot1", "abilitySlot2"];
/// `inventorycommon/const.py` fighter groups.
pub(super) const LIGHT: [i32; 1] = [1652];
pub(super) const SUPPORT: [i32; 1] = [1537];
pub(super) const HEAVY: [i32; 1] = [1653];
pub(super) const STANDUP_LIGHT: [i32; 1] = [4777];
pub(super) const STANDUP_SUPPORT: [i32; 1] = [4778];
pub(super) const STANDUP_HEAVY: [i32; 1] = [4779];

pub(super) struct ClassGroups<'a> {
    pub light: &'a [i32],
    pub support: &'a [i32],
    pub heavy: &'a [i32],
    pub standup_light: &'a [i32],
    pub standup_support: &'a [i32],
    pub standup_heavy: &'a [i32],
}

pub(super) struct Extracted {
    pub bytes: Vec<u8>,
    pub sources: BTreeMap<String, SourceIdentity>,
}

pub(super) struct SourceIdentity { pub sha256: String, pub bytes: u64 }

struct Cache { key: String, value: String }

fn open(path: &Path) -> Result<Vec<Cache>> {
    let uri = format!("file:{}?mode=ro", path.display());
    let connection = Connection::open_with_flags(&uri, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI)
        .with_context(|| format!("opening {path:?}"))?;
    let mut statement = connection.prepare("SELECT key, value FROM cache ORDER BY key")?;
    let rows = statement.query_map([], |row| Ok(Cache { key: row.get(0)?, value: row.get(1)? }))?;
    rows.collect::<Result<Vec<_>, _>>().context("reading fighter cache")
}

fn object(text: &str, key: &str) -> Result<Map<String, Value>> {
    let value: Value = serde_json::from_str(text).with_context(|| format!("fighter cache {key} is not JSON"))?;
    fn plain(value: &Value) -> bool {
        match value {
            Value::Null => false,
            Value::Array(items) => items.iter().all(plain),
            Value::Object(fields) => fields.values().all(plain),
            _ => true,
        }
    }
    ensure!(plain(&value), "fighter cache {key} contains null");
    value.as_object().cloned().with_context(|| format!("fighter cache {key} is not an object"))
}

fn flag(row: &Map<String, Value>, key: &str) -> Result<bool> {
    row.get(key).and_then(Value::as_bool).with_context(|| format!("fighter field {key} must be a boolean"))
}

fn count(row: &Map<String, Value>, key: &str) -> Result<i64> {
    row.get(key).and_then(Value::as_i64).filter(|value| *value > 0)
        .with_context(|| format!("fighter field {key} must be a positive integer"))
}

fn seconds(value: &Value, key: &str) -> Result<f64> {
    value.as_f64().filter(|value| value.is_finite() && *value >= 0.0)
        .with_context(|| format!("fighter field {key} must be a finite nonnegative number"))
}

/// Preserves every declared ability attribute; the optional ones stay absent
/// when the cache omits them.
fn ability(data: &Map<String, Value>) -> Result<()> {
    let mode = data.get("targetMode").and_then(Value::as_str)
        .filter(|mode| TARGET_MODES.contains(mode)).context("fighter ability targetMode")?;
    ensure!(!mode.is_empty(), "fighter ability targetMode");
    count(data, "displayNameID")?;
    count(data, "iconID")?;
    flag(data, "disallowInHighSec")?;
    flag(data, "disallowInLowSec")?;
    for optional in ["tooltipTextID", "turretGraphicID"] { if data.contains_key(optional) { count(data, optional)?; } }
    if data.contains_key("allowInForceField") { flag(data, "allowInForceField")?; }
    Ok(())
}

/// Preserves the optional charge round and cooldown the type declares.
fn slot(entry: &Map<String, Value>) -> Result<()> {
    count(entry, "abilityID")?;
    if let Some(cooldown) = entry.get("cooldownSeconds") { seconds(cooldown, "cooldownSeconds")?; }
    if let Some(charges) = entry.get("charges") {
        let charges = charges.as_object().context("fighter slot charges must be an object")?;
        count(charges, "chargeCount")?;
        seconds(charges.get("rearmTimeSeconds").context("fighter slot rearmTimeSeconds")?, "rearmTimeSeconds")?;
    }
    Ok(())
}

fn classes(groups: &ClassGroups<'_>, group: i32) -> Option<&'static str> {
    [
        (groups.light, "LIGHT"), (groups.support, "SUPPORT"), (groups.heavy, "HEAVY"),
        (groups.standup_light, "STANDUP_LIGHT"), (groups.standup_support, "STANDUP_SUPPORT"), (groups.standup_heavy, "STANDUP_HEAVY"),
    ].into_iter().find(|(ids, _)| ids.contains(&group)).map(|(_, name)| name)
}

/// `type_groups` maps each cached fighter type to its inventory group. The
/// group, not the type id, selects one of the six original classes.
pub(super) fn extract(root: &Path, build: &str, type_groups: &BTreeMap<i32, i32>, groups: &ClassGroups<'_>) -> Result<Extracted> {
    ensure!(input::ordinary(build) && !build.contains('.'), "invalid fighter client build");
    let root = root.canonicalize().context("fighter cache root")?;
    let mut sources = BTreeMap::new();
    let mut files = BTreeMap::new();
    for name in [ABILITIES, BY_TYPE] {
        let path = root.join(name);
        let resolved = path.canonicalize().with_context(|| format!("missing {name}"))?;
        ensure!(resolved.starts_with(&root) && resolved.file_name().and_then(|n| n.to_str()) == Some(name), "fighter cache escapes root");
        let bytes = input::read_regular(&resolved)?;
        sources.insert(name.to_owned(), SourceIdentity { sha256: input::hash(&bytes), bytes: u64::try_from(bytes.len())? });
        files.insert(name, open(&resolved)?);
    }
    let abilities = files.remove(ABILITIES).context("missing fighter abilities")?;
    let mapped = files.remove(BY_TYPE).context("missing fighter type mappings")?;
    ensure!(abilities.len() == ABILITY_COUNT && mapped.len() == TYPE_COUNT, "unexpected fighter cache inventory");
    let mut ability_rows = Vec::new();
    let mut definitions = BTreeMap::<i64, Map<String, Value>>::new();
    for row in &abilities {
        let ability_id: i64 = row.key.parse().context("fighter ability key")?;
        ensure!(ability_id > 0 && ability_id.to_string() == row.key, "invalid fighter ability key");
        let data = object(&row.value, &row.key)?;
        ability(&data)?;
        ensure!(definitions.insert(ability_id, data.clone()).is_none(), "duplicate fighter ability {ability_id}");
        ability_rows.push(serde_json::json!({ "key": ability_id, "data": Value::Object(data) }));
    }
    let mut referenced = BTreeMap::<i64, u64>::new();
    let mut class_counts = BTreeMap::new();
    for name in ["LIGHT", "SUPPORT", "HEAVY", "STANDUP_LIGHT", "STANDUP_SUPPORT", "STANDUP_HEAVY"] { class_counts.insert(name.to_owned(), 0u64); }
    let mut type_rows = Vec::new();
    for row in &mapped {
        let data = object(&row.value, &row.key)?;
        let type_id: i32 = row.key.parse().context("fighter type key")?;
        ensure!(type_id > 0 && type_id.to_string() == row.key, "invalid fighter type key");
        let group = type_groups.get(&type_id).copied().with_context(|| format!("fighter type {type_id} has no group"))?;
        let class = classes(groups, group).with_context(|| format!("fighter type {type_id} group {group} is not a fighter class"))?;
        *class_counts.entry(class.to_owned()).or_insert(0) += 1;
        ensure!(data.keys().all(|key| SLOTS.contains(&key.as_str())), "fighter type {type_id} declares an unknown slot");
        let declared: Vec<&str> = SLOTS.into_iter().filter(|name| data.contains_key(*name)).collect();
        ensure!(SLOTS.starts_with(&declared), "fighter type {type_id} slot order is not a contiguous prefix");
        for name in declared {
            let entry = data[name].as_object().with_context(|| format!("fighter slot {name} on {type_id} must be an object"))?;
            slot(entry)?;
            let ability_id = entry["abilityID"].as_i64().context("fighter slot abilityID")?;
            ensure!(definitions.contains_key(&ability_id), "fighter type {type_id} references missing ability {ability_id}");
            *referenced.entry(ability_id).or_insert(0) += 1;
        }
        type_rows.push(serde_json::json!({ "key": type_id, "group": group, "class": class, "data": Value::Object(data) }));
    }
    ensure!(class_counts.values().sum::<u64>() == TYPE_COUNT as u64, "fighter type classes do not cover the cache");
    let unused: Vec<i64> = definitions.keys().copied().filter(|id| !referenced.contains_key(id)).collect();
    let data = serde_json::json!({
        "abilities": ability_rows,
        "types": type_rows,
        "classes": class_counts,
        "referenced_abilities": referenced.len(),
        "unused_ability_ids": unused,
    });
    let envelope = serde_json::json!({
        "schema": "infinity-content-dataset",
        "schema_version": 1,
        "client_build": build,
        "source_resource": SOURCE_RESOURCE,
        "records": [{ "key": "", "data": data }],
    });
    Ok(Extracted { bytes: serde_json::to_vec(&envelope)?, sources })
}
