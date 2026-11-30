//! Retained mobile-beacon routing and fixed decay qualification.
//! Component enableInteractionExtensions is a capability, not a renewal event:
//! automatic activation, reads and damage never extend a deployed beacon.
use std::collections::BTreeSet;
use mlua::{Table, Value};

pub(super) fn compile(result: &Table) -> mlua::Result<BTreeSet<i32>> {
    let mut types = BTreeSet::new();
    match result.get::<Value>("cynos")? {
        Value::Nil => return Ok(types),
        Value::Table(table) => for pair in table.pairs::<String, String>() {
            let (id, rule) = pair?;
            let id = id.parse::<i32>().ok().filter(|id| *id > 0)
                .ok_or_else(|| mlua::Error::runtime("invalid beacon type"))?;
            if rule != "fixed_expiry_no_scoop" { return Err(mlua::Error::runtime("unsupported beacon policy")); }
            types.insert(id);
        },
        _ => return Err(mlua::Error::runtime("invalid beacon policy")),
    }
    Ok(types)
}
