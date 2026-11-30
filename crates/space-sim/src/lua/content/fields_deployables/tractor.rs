//! Retained automatic-tractor target routing. Client autoTractorBeam numbers
//! remain SDE-owned; authored families never imply automatic salvage. Old
//! packages without this table keep their original non-tractor semantics.
use std::collections::BTreeMap;
use mlua::{Table, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetFamily { Loot, Corpse }

pub(super) fn compile(result: &Table) -> mlua::Result<BTreeMap<i32, TargetFamily>> {
    let mut routes = BTreeMap::new();
    match result.get::<Value>("tractors")? {
        Value::Nil => return Ok(routes),
        Value::Table(table) => for pair in table.pairs::<String, String>() {
            let (key, family) = pair?;
            let id = key.parse::<i32>().ok().filter(|id| *id > 0)
                .ok_or_else(|| mlua::Error::runtime("invalid tractor type"))?;
            let family = match family.as_str() {
                "loot" => TargetFamily::Loot,
                "corpse" => TargetFamily::Corpse,
                _ => return Err(mlua::Error::runtime("invalid tractor target family")),
            };
            routes.insert(id, family);
        },
        _ => return Err(mlua::Error::runtime("invalid tractor policy")),
    }
    if !routes.is_empty() {
        let rules = super::table_at(result, "tractor_rules")?;
        super::keys(&rules, &["expiry_destroy_all", "interaction_renewal", "scoop_ejects_cargo", "automatic_salvage"])?;
        for (key, expected) in [("expiry_destroy_all", true), ("interaction_renewal", false), ("scoop_ejects_cargo", true), ("automatic_salvage", false)] {
            if rules.get::<Value>(key)? != Value::Boolean(expected) {
                return Err(mlua::Error::runtime("unsupported automatic tractor terminal policy"));
            }
        }
    }
    Ok(routes)
}
