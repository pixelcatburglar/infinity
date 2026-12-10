//! Immutable native station and skyhook directional locators indexed by type.
//! `fsdBuiltData/common/graphicLocations.py:GetDirectionalLocators` supplies
//! docking directions and named skyhook silo placement. Docking retains its
//! client fallback; skyhook placement requires its named locator. Malformed
//! locators fail startup; graphic spawn points may have no direction.
use std::collections::HashMap;
use crate::rows::graphic_locations as dao;
use infinity_core::vector::V3;

pub struct DirectionalLocator {
    pub name: Option<String>,
    pub category: String,
    pub position: V3,
    pub direction: V3,
}

pub struct GraphicLocations(HashMap<i32, Vec<DirectionalLocator>>);

impl GraphicLocations {
    pub fn from_rows(rows: Vec<dao::GraphicLocationRow>) -> anyhow::Result<Self> {
        let mut by_type = HashMap::new();
        for row in rows {
            let value: serde_json::Value = serde_json::from_str(&row.directional_locators)?;
            let entries = match &value {
                serde_json::Value::Null => continue,
                serde_json::Value::Array(entries) => entries,
                _ => anyhow::bail!("invalid directional locators for type {}", row.type_id),
            };
            let mut locators = Vec::with_capacity(entries.len());
            for entry in entries {
                let name = entry.get("name").and_then(|v| v.as_str()).map(str::to_owned);
                let category = entry.get("category").and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("invalid locator category for type {}", row.type_id))?;
                let vector = |name: &str| -> anyhow::Result<V3> {
                    let array = entry.get(name).and_then(|v| v.as_array())
                        .filter(|a| a.len() == 3).ok_or_else(|| anyhow::anyhow!("invalid locator {name} for type {}", row.type_id))?;
                    let component = |i: usize| array[i].as_f64().filter(|v| v.is_finite())
                        .ok_or_else(|| anyhow::anyhow!("invalid locator {name} for type {}", row.type_id));
                    Ok([component(0)?, component(1)?, component(2)?])
                };
                let position = vector("position")?;
                let direction = vector("direction")?;
                anyhow::ensure!(category == "graphicSpawnPoint" || direction != [0.0; 3], "zero locator direction for type {}", row.type_id);
                locators.push(DirectionalLocator { name, category: category.to_owned(), position, direction });
            }
            by_type.insert(row.type_id, locators);
        }
        Ok(Self(by_type))
    }

    pub fn get(&self, type_id: i32) -> &[DirectionalLocator] {
        self.0.get(&type_id).map(Vec::as_slice).unwrap_or(&[])
    }
}

#[cfg(test)] mod tests;
