//! Alpha skill caps from startup sde_native.clonegrades, mirroring clonegrade/storage.py.
//! All native race families are retained; missing races or skills have a zero cap.
//! Subscription grade and runtime skill-effect suppression are not modeled here.
use std::collections::HashMap;
use serde::Deserialize;
use infinity_core::consts::dogma::MAX_SKILL_LEVEL;

/// Native clonegrades keys: Caldari, Minmatar, Amarr and Gallente race masks.
pub const ALPHA_RACES: [i32; 4] = [1, 2, 4, 8];

#[derive(Deserialize)]
struct Row {
    #[serde(rename = "_key")]
    race: i32,
    skills: Vec<Skill>,
}
#[derive(Deserialize)]
struct Skill {
    #[serde(rename = "typeID")]
    id: i32,
    level: i32,
}
pub struct CloneGrades {
    caps: HashMap<i32, HashMap<i32, i32>>,
}
impl CloneGrades {
    pub fn from_rows(rows: Vec<String>, valid_skill: impl Fn(i32) -> bool) -> anyhow::Result<Self> {
        let mut caps = HashMap::new();
        for data in rows {
            let row: Row = serde_json::from_str(&data)?;
            anyhow::ensure!(ALPHA_RACES.contains(&row.race) && !row.skills.is_empty(), "invalid Alpha clone family {}", row.race);
            let mut skills = HashMap::with_capacity(row.skills.len());
            for skill in row.skills {
                anyhow::ensure!(skill.id > 0 && valid_skill(skill.id) && (1..=MAX_SKILL_LEVEL).contains(&skill.level), "invalid Alpha skill {}", skill.id);
                anyhow::ensure!(skills.insert(skill.id, skill.level).is_none(), "duplicate Alpha skill {}", skill.id);
            }
            anyhow::ensure!(caps.insert(row.race, skills).is_none(), "duplicate Alpha clone family {}", row.race);
        }
        anyhow::ensure!(caps.len() == ALPHA_RACES.len(), "missing Alpha clone families");
        Ok(Self { caps })
    }
    pub fn alpha_cap(&self, race_id: i32, skill_id: i32) -> i32 {
        self.caps.get(&race_id).and_then(|skills| skills.get(&skill_id)).copied().unwrap_or(0)
    }
    pub fn skill_count(&self, race_id: i32) -> usize {
        self.caps.get(&race_id).map_or(0, HashMap::len)
    }
}

#[cfg(test)]
mod tests;
