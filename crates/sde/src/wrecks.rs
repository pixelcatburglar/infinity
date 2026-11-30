//! Immutable native wreck mappings used by NPC combat and ordinary ship loss.
//! No direct client mirror; `sde_native.wrecks` supplies group and race
//! mappings and `sde_native.types` the explicit per-type `wreckTypeID`.
//! Wreck dimensions come from canonical types; other wreck fields are unsupported.
use std::collections::HashMap;
use crate::rows::wrecks as dao;

pub struct Wrecks {
    mappings: HashMap<i32, HashMap<i32, i32>>,
    by_type: HashMap<i32, i32>,
}
impl Wrecks {
    pub fn from_rows(rows: Vec<dao::WreckRow>, type_wrecks: Vec<dao::TypeWreckRow>) -> anyhow::Result<Self> {
        let mut mappings: HashMap<i32, HashMap<i32, i32>> = HashMap::new();
        for row in rows {
            if let (Ok(group), Some(race), Some(kind)) = (row.group_key.parse::<i32>(), row.race_key, row.type_id) {
                if let Ok(race_id) = race.parse::<i32>() {
                    if group.to_string() == row.group_key && race_id.to_string() == race {
                        mappings.entry(group).or_default().insert(race_id, kind.parse()?);
                    }
                }
            }
        }
        let mut by_type = HashMap::new();
        for row in type_wrecks {
            by_type.insert(row.type_id, row.wreck_type_id);
        }
        Ok(Self { mappings, by_type })
    }
    /// Every published ship that can die in space must resolve to a valid
    /// wreck, using explicit native mappings before the group/race fallback.
    /// Capsule-group hulls are the defined no-wreck branch.
    pub fn validate_ships(&self, types: &super::types::Types) -> anyhow::Result<()> {
        for ty in types.iter() {
            if ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP) || ty.published != Some(true)
                || ty.group_id == Some(infinity_core::consts::GROUP_CAPSULE) { continue; }
            let Some(group) = ty.group_id else {
                anyhow::bail!("published ship type {} has no group", ty.type_id);
            };
            match self.get(ty.type_id, group, ty.race_id.unwrap_or(0)) {
                Some(kind) if types.get(kind).and_then(|w| w.group_id) == Some(infinity_core::consts::GROUP_WRECK) => {}
                other => anyhow::bail!("ship type {} has no valid wreck mapping (resolved {other:?})", ty.type_id),
            }
        }
        Ok(())
    }
    /// Resolve the wreck type of one hull: the explicit native `wreckTypeID`
    /// first, then the group/race mapping, then the same group's race-0 row.
    pub fn get(&self, type_id: i32, group: i32, race: i32) -> Option<i32> {
        if let Some(kind) = self.by_type.get(&type_id) { return Some(*kind); }
        let races = self.mappings.get(&group)?;
        races.get(&race).or_else(|| races.get(&0)).copied()
    }
}

#[cfg(test)] mod tests;
