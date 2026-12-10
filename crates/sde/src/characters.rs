//! Immutable startup character creation and NPC identity data.
//! No direct client mirror; character selection and skill services consume it.
//! Sources are ordered typed race, bloodline and NPC rows and native schools.
//! Live agent corporations are indexed once; other fields are not retained.

use std::collections::HashMap;

pub struct StartingSkill { pub type_id: i32, pub level: i32 }
pub struct Race { pub race_id: i64, pub ship_type_id: Option<i32>, pub skills: Vec<StartingSkill> }
pub struct Bloodline {
    pub bloodline_id: i64, pub race_id: Option<i64>, pub charisma: Option<i32>, pub intelligence: Option<i32>,
    pub memory: Option<i32>, pub perception: Option<i32>, pub willpower: Option<i32>,
}
pub struct NpcCharacter {
    pub character_id: i64, pub corporation_id: Option<i64>, pub name: Option<String>,
    pub gender: Option<i32>, pub name_id: Option<i64>, pub is_agent: bool, pub deleted: bool,
}
pub struct School {
    pub school_id: i64, pub race_id: Option<i32>, pub corporation_id: Option<i64>,
    pub starting_stations: Vec<i64>,
}

pub struct Characters {
    races: Vec<Race>, bloodlines: Vec<Bloodline>, npc_characters: Vec<NpcCharacter>, schools: Vec<School>,
    schools_by_race: HashMap<i32, Vec<usize>>, agent_corporation_ids: Vec<i64>,
}

impl Characters {
    pub fn from_rows(mut races: Vec<Race>, skills: Vec<(i64, StartingSkill)>, bloodlines: Vec<Bloodline>, npc_characters: Vec<NpcCharacter>, schools: Vec<School>) -> Self {
        for (race_id, skill) in skills {
            if let Ok(index) = races.binary_search_by_key(&race_id, |race| race.race_id) {
                races[index].skills.push(skill);
            }
        }
        let mut schools_by_race: HashMap<i32, Vec<usize>> = HashMap::new();
        for (index, school) in schools.iter().enumerate() {
            if let Some(race_id) = school.race_id {
                schools_by_race.entry(race_id).or_default().push(index);
            }
        }
        let mut agent_corporation_ids: Vec<i64> = npc_characters.iter()
            .filter(|row| row.is_agent && !row.deleted)
            .filter_map(|row| row.corporation_id)
            .filter(|&id| id > 0)
            .collect();
        agent_corporation_ids.sort_unstable();
        agent_corporation_ids.dedup();
        Self { races, bloodlines, npc_characters, schools, schools_by_race, agent_corporation_ids }
    }

    pub fn race(&self, id: i64) -> Option<&Race> {
        self.races.binary_search_by_key(&id, |row| row.race_id).ok().map(|index| &self.races[index])
    }
    pub fn races(&self) -> impl Iterator<Item = &Race> { self.races.iter() }
    pub fn bloodline(&self, id: i64) -> Option<&Bloodline> {
        self.bloodlines.binary_search_by_key(&id, |row| row.bloodline_id).ok().map(|index| &self.bloodlines[index])
    }
    pub fn npc_character(&self, id: i64) -> Option<&NpcCharacter> {
        self.npc_characters.binary_search_by_key(&id, |row| row.character_id).ok().map(|index| &self.npc_characters[index])
    }
    pub fn school(&self, id: i64) -> Option<&School> {
        self.schools.binary_search_by_key(&id, |row| row.school_id).ok().map(|index| &self.schools[index])
    }
    pub fn schools_for_race(&self, race: i32) -> impl Iterator<Item = &School> {
        self.schools_by_race.get(&race).into_iter().flatten().map(|&index| &self.schools[index])
    }
    pub fn npc_characters(&self) -> impl Iterator<Item = &NpcCharacter> { self.npc_characters.iter() }
    pub fn agent_corporation_ids(&self) -> &[i64] { &self.agent_corporation_ids }
}

#[cfg(test)] mod tests;
