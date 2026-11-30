//! Validated `enforceCriminalFlag` components from `sde_native.spacecomponentsbytype`.
//!
//! The client reads the component in
//! `spacecomponents/common/components/enforcecriminalflag.py`: a type has the
//! component only when that object is present, and the two flags are its
//! `enforceSuspectFlag` and `enforceCriminalFlag` attributes. The native rows
//! store those attributes as integers, where 0 is false and 1 is true.
//! A type absent from this projection has no component; absence is not a flag.

use std::collections::BTreeMap;

use anyhow::{ensure, Context};
use serde_json::Value;

use super::types::Types;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Component {
    pub enforce_suspect: bool,
    pub enforce_criminal: bool,
}

pub struct Crimewatch {
    components: BTreeMap<i32, Component>,
}

impl Crimewatch {
    /// The component of `type_id`, or `None` when the type has none.
    pub fn get(&self, type_id: i32) -> Option<Component> { self.components.get(&type_id).copied() }

    pub fn from_rows(rows: Vec<crate::rows::crimewatch::ComponentRow>, types: &Types) -> anyhow::Result<Self> {
        let mut components = BTreeMap::new();
        for row in rows {
            let data: Value = serde_json::from_str(&row.data).context("spacecomponentsbytype.data invalid JSON")?;
            let key = integer(&data, "_key")?;
            let type_id = i32::try_from(key).context("spacecomponentsbytype._key exceeds a type id")?;
            ensure!(row.key.as_deref() == Some(type_id.to_string().as_str()), "spacecomponentsbytype.key mismatch for {type_id}");
            ensure!(types.get(type_id).is_some(), "enforceCriminalFlag type {type_id} is not in the inventory");
            let component = object(&data, "enforceCriminalFlag")?;
            let parsed = Component {
                enforce_suspect: flag(component, "enforceSuspectFlag")?,
                enforce_criminal: flag(component, "enforceCriminalFlag")?,
            };
            ensure!(components.insert(type_id, parsed).is_none(), "spacecomponentsbytype duplicate enforceCriminalFlag for {type_id}");
        }
        Ok(Self { components })
    }
}

fn object<'a>(value: &'a Value, key: &str) -> anyhow::Result<&'a Value> {
    let child = value.get(key).with_context(|| format!("missing {key}"))?;
    ensure!(child.is_object(), "{key} must be an object");
    Ok(child)
}

fn integer(value: &Value, key: &str) -> anyhow::Result<i64> {
    value.get(key).and_then(Value::as_i64).with_context(|| format!("{key} must be an integer"))
}

/// Native component flags are integers: 0 is false and 1 is true.
fn flag(value: &Value, key: &str) -> anyhow::Result<bool> {
    match integer(value, key)? {
        0 => Ok(false),
        1 => Ok(true),
        other => anyhow::bail!("{key} must be 0 or 1, got {other}"),
    }
}
