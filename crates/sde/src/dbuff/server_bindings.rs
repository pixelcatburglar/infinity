//! Startup-only industrial-invulnerability collection replacements.
//! Native rows stay readable. Collections 3 and 58 are replaced by one
//! compiled definition each: velocity PostPercent, and ordinary category-18
//! weapon multipliers PostPercent. Other collections keep native behavior.
use std::collections::BTreeSet;

use anyhow::{ensure, Context};
use infinity_core::consts::{CATEGORY_DRONE, dogma::{ATTR_DAMAGE_MULTIPLIER, ATTR_MAX_VELOCITY, ATTR_MISSILE_DAMAGE_MULTIPLIER}};
use serde::Deserialize;

use super::{compile_collection, BindingIdentity, BINDING_REVISION, BINDING_SCHEMA, Dbuffs, RawCollection, RawGroupAttribute};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Envelope {
    schema: String,
    revision: String,
    collections: Vec<AuthoredCollection>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AuthoredCollection {
    #[serde(rename = "_key")]
    key: i64,
    aggregate_mode: String,
    operation_name: String,
    #[serde(default)]
    item_modifiers: Vec<super::RawAttribute>,
    #[serde(default)]
    location_category_modifiers: Vec<CategoryModifier>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryModifier {
    #[serde(rename = "categoryID")]
    category: i64,
    #[serde(rename = "dogmaAttributeID")]
    attribute: i64,
}

/// Compile and install the authored replacements. A missing attribute or a
/// category with no loaded groups refuses startup; native rows are untouched
/// until both replacements compile.
pub(super) fn bind(dbuffs: &mut Dbuffs, types: &super::super::types::Types, dogma: &super::super::dogma::Dogma, authored_bytes: &'static [u8]) -> anyhow::Result<()> {
    let envelope: Envelope = serde_json::from_slice(authored_bytes).context("invalid industrial invulnerability bindings")?;
    ensure!(envelope.schema == BINDING_SCHEMA && envelope.revision == BINDING_REVISION, "industrial invulnerability binding identity mismatch");
    ensure!(envelope.collections.len() == 2, "industrial invulnerability binding must name collections 3 and 58");
    let mut resolved = String::new();
    let mut compiled = Vec::with_capacity(2);
    for authored in &envelope.collections {
        let raw = expand(authored, types, dogma)?;
        let key = authored.key.to_string();
        let (id, collection) = compile_collection(&key, raw)?;
        resolved.push_str(&super::resolved_text(id, collection.aggregate as u8, collection.modifiers.iter().map(|row| (row.modifier.func.as_str(), row.modifier.op, row.modifier.modified, row.modifier.group, row.modifier.skill))));
        compiled.push((id, collection));
    }

    ensure!(compiled.iter().map(|(id, _)| *id).collect::<BTreeSet<_>>().len() == 2, "duplicate industrial invulnerability collection");
    let identity = BindingIdentity {
        schema: BINDING_SCHEMA, revision: BINDING_REVISION,
        authored_sha256: infinity_core::hash::sha256_hex(authored_bytes),
        resolved_sha256: infinity_core::hash::sha256_hex(resolved.as_bytes()),
    };
    for (id, collection) in compiled { dbuffs.install_effective(id, collection, identity.clone()); }


    Ok(())
}

fn expand(authored: &AuthoredCollection, types: &super::super::types::Types, dogma: &super::super::dogma::Dogma) -> anyhow::Result<RawCollection> {
    ensure!(matches!(authored.key, 3 | 58) && authored.aggregate_mode == "Minimum" && authored.operation_name == "PostPercent", "unapproved industrial invulnerability collection");
    for modifier in &authored.item_modifiers {
        ensure!(dogma.attribute(i32::try_from(modifier.attribute).unwrap_or(0)).is_some(), "industrial invulnerability attribute missing");
    }
    let mut groups = Vec::new();
    for modifier in &authored.location_category_modifiers {
        ensure!(modifier.category == i64::from(CATEGORY_DRONE), "industrial invulnerability category is not drones");
        ensure!(matches!(modifier.attribute, x if x == i64::from(ATTR_DAMAGE_MULTIPLIER) || x == i64::from(ATTR_MISSILE_DAMAGE_MULTIPLIER)), "industrial invulnerability weapon attribute unapproved");
        ensure!(dogma.attribute(i32::try_from(modifier.attribute).unwrap_or(0)).is_some(), "industrial invulnerability attribute missing");
        let mut ids = BTreeSet::new();
        for ty in types.iter() {
            if ty.category_id != Some(CATEGORY_DRONE) { continue; }
            let Some(group) = ty.group_id else { continue };
            ensure!(types.group(group).and_then(|row| row.category_id) == Some(CATEGORY_DRONE), "industrial invulnerability group category mismatch");
            ids.insert(i64::from(group));
        }
        ensure!(!ids.is_empty(), "industrial invulnerability category has no loaded groups");
        for group in ids {
            groups.push(RawGroupAttribute { group, attribute: modifier.attribute });
        }
    }
    if authored.key == 3 {
        ensure!(authored.item_modifiers.len() == 1 && authored.item_modifiers[0].attribute == i64::from(ATTR_MAX_VELOCITY) && groups.is_empty(), "collection 3 binding mismatch");
    } else {
        ensure!(authored.item_modifiers.is_empty() && groups.len() >= 2 && groups.iter().any(|row| row.attribute == i64::from(ATTR_DAMAGE_MULTIPLIER)) && groups.iter().any(|row| row.attribute == i64::from(ATTR_MISSILE_DAMAGE_MULTIPLIER)), "collection 58 binding mismatch");
    }
    Ok(RawCollection {
        key: authored.key,
        aggregate_mode: authored.aggregate_mode.clone(),
        operation_name: authored.operation_name.clone(),
        item_modifiers: authored.item_modifiers.clone(),
        location_modifiers: Vec::new(),
        location_group_modifiers: groups,
        location_required_skill_modifiers: Vec::new(),
    })
}


#[cfg(test)]
mod tests;
