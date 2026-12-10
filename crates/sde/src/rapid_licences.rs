//! Startup rapid-licence targets from sde_native.skillrapidlicences and native skill prerequisites.
//! Mirrors skillsvc.HandleSkillRapidLicences; only published licences are exposed.
//! Explicit target order is retained; grants, refunds and inventory state belong to callers.
use std::collections::{BTreeMap, HashMap, HashSet};
use serde::Deserialize;
use infinity_core::consts::dogma::MAX_SKILL_LEVEL;
use crate::skill_plans::SkillPlans;

#[derive(Deserialize)]
struct Row {
    #[serde(rename = "_key")]
    key: i32,
    #[serde(rename = "typeID")]
    type_id: i32,
    #[serde(rename = "skillLevels")]
    skills: Vec<Target>,
}
#[derive(Deserialize)]
struct Target {
    #[serde(rename = "skillID")]
    id: i32,
    level: i32,
}

pub struct Licence {
    pub targets: Vec<(i32, i32)>,
    pub closure: Vec<(i32, i32)>,
}
pub struct RapidLicences {
    licences: HashMap<i32, Licence>,
}
impl RapidLicences {
    pub fn from_rows(
        rows: Vec<String>, published: impl Fn(i32) -> bool,
        valid_skill: impl Fn(i32) -> bool, plans: &SkillPlans,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(!rows.is_empty(), "missing rapid-licence catalogue");
        let mut keys = HashSet::new();
        let mut types = HashSet::new();
        let mut licences = HashMap::new();
        for data in rows {
            let row: Row = serde_json::from_str(&data)?;
            anyhow::ensure!(row.key > 0 && row.type_id > 0 && keys.insert(row.key) && types.insert(row.type_id), "invalid or duplicate rapid-licence identity");
            if !published(row.type_id) { continue; }
            anyhow::ensure!(!row.skills.is_empty(), "empty published rapid licence {}", row.type_id);
            let mut targets: Vec<(i32, i32)> = Vec::with_capacity(row.skills.len());
            let mut required = BTreeMap::new();
            for skill in row.skills {
                anyhow::ensure!(skill.id > 0 && valid_skill(skill.id) && (1..=MAX_SKILL_LEVEL).contains(&skill.level), "invalid rapid-licence target");
                match required.entry(skill.id) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(skill.level);
                        targets.push((skill.id, skill.level));
                    }
                    std::collections::btree_map::Entry::Occupied(mut entry) => {
                        let level = (*entry.get()).max(skill.level);
                        entry.insert(level);
                        if let Some(target) = targets.iter_mut().find(|target| target.0 == skill.id) {
                            target.1 = level;
                        }
                    }
                }
            }
            let mut pending = targets.clone();
            let mut visited = HashSet::new();
            while let Some((id, level)) = pending.pop() {
                anyhow::ensure!(id > 0 && valid_skill(id) && (1..=MAX_SKILL_LEVEL).contains(&level), "invalid skill {id} level {level} in rapid licence {}", row.type_id);
                anyhow::ensure!(!plans.is_cyclic(id), "cyclic prerequisites for rapid licence {} skill {id}", row.type_id);
                if !visited.insert(id) { continue; }
                for &(id, level) in plans.requirements(id) {
                    required.entry(id).and_modify(|current| *current = (*current).max(level)).or_insert(level);
                    pending.push((id, level));
                }
            }
            let mut closure = Vec::with_capacity(required.len());
            for &(id, _) in &targets {
                if let Some(level) = required.remove(&id) { closure.push((id, level)); }
            }
            closure.extend(required);
            licences.insert(row.type_id, Licence { targets, closure });
        }
        Ok(Self { licences })
    }
    pub fn get(&self, id: i32) -> Option<&Licence> { self.licences.get(&id) }
    pub fn len(&self) -> usize { self.licences.len() }
    pub fn is_empty(&self) -> bool { self.licences.is_empty() }
}

#[cfg(test)]
mod tests;
