//! Immutable projected mission, research-agent and epic-arc data for agent services.
//! The client consumes epic journal messages via `evemissions.common.epic_arcs_data`
//! and research fields via `eve/client/script/ui/shared/agent/agents.py`.
//! Sources are startup projections from native missions, epic arcs, NPC characters
//! and published datacore dogma; runtime mission and research state is excluded.

use std::collections::HashSet;

pub mod research;

pub struct Mission {
    pub mission_id: i32,
    pub name_id: Option<i64>,
    pub has_name: bool,
    pub template: Option<String>,
    pub dungeon_id: Option<i32>,
    pub faction_id: Option<i64>,
    pub cargo_type: Option<i32>,
    pub cargo_qty: Option<i32>,
    pub reward_type: Option<i32>,
    pub reward_quantity: Option<i64>,
    pub reward_lp: Option<i64>,
    /// Authored ISK-only timed reward; non-ISK bonuses are not projected here.
    pub bonus_isk: i64,
    pub bonus_minutes: i64,
    pub messages: Vec<JournalMessage>,
}
impl Mission {
    pub fn message(&self, key: &str) -> Option<i64> { self.messages.binary_search_by(|message| message.key.as_str().cmp(key)).ok().and_then(|i| self.messages[i].message_id) }
    pub fn has_message(&self, key: &str) -> bool { self.messages.binary_search_by(|message| message.key.as_str().cmp(key)).is_ok() }
}

pub struct ArcStep {
    pub mission_id: i32,
    pub arc: i64,
    /// The arc's own faction, absent for arcs without a faction affiliation.
    pub faction_id: Option<i64>,
    pub agent: i64,
    pub next: Vec<i32>,
    pub fail: Option<i32>,
    pub start: bool,
}
impl ArcStep {
    /// Decode the existing textual next-mission list from the native projection.
    pub fn from_parts(mission_id: i32, arc: i64, faction_id: Option<i64>, agent: i64, next: &str, fail: Option<i32>) -> Self {
        Self {
            mission_id, arc, faction_id, agent,
            next: next.trim_matches(|c| c == '[' || c == ']').split(',').filter_map(|n| n.trim().parse().ok()).collect(),
            fail, start: true,
        }
    }
}
pub struct JournalMessage {
    pub key: String,
    pub mission_id: i32,
    pub message_id: Option<i64>,
}
pub struct Missions {
    rows: Vec<Mission>,
    steps: Vec<ArcStep>,
    journal: Vec<(usize, usize)>,
    pub research: research::Research,
}
impl Missions {
    pub fn from_rows(mut rows: Vec<Mission>, messages: Vec<JournalMessage>, mut steps: Vec<ArcStep>) -> Self {
        for message in messages {
            if let Ok(index) = rows.binary_search_by_key(&message.mission_id, |row| row.mission_id) {
                rows[index].messages.push(message);
            }
        }
        let mut journal = Vec::new();
        for (mission_position, mission) in rows.iter_mut().enumerate() {
            mission.messages.sort_unstable_by(|a, b| a.key.cmp(&b.key));
            for (message_position, message) in mission.messages.iter().enumerate() {
                if message.key.starts_with("messages.epicMission.journalText.") {
                    journal.push((mission_position, message_position));
                }
            }
        }
        journal.sort_unstable_by(|&(am, ai), &(bm, bi)| {
            let a = &rows[am].messages[ai];
            let b = &rows[bm].messages[bi];
            a.key.cmp(&b.key).then(a.mission_id.cmp(&b.mission_id))
        });
        let followers: HashSet<i32> = steps.iter().flat_map(|step| step.next.iter().copied()).collect();
        for step in &mut steps { step.start = !followers.contains(&step.mission_id); }
        Self { rows, steps, journal, research: research::Research::default() }
    }
    pub fn get(&self, id: i32) -> Option<&Mission> { self.rows.binary_search_by_key(&id, |row| row.mission_id).ok().map(|i| &self.rows[i]) }
    pub fn iter(&self) -> impl Iterator<Item = &Mission> { self.rows.iter() }
    pub fn step(&self, id: i32) -> Option<&ArcStep> { self.steps.binary_search_by_key(&id, |step| step.mission_id).ok().map(|i| &self.steps[i]) }
    pub fn steps(&self) -> impl Iterator<Item = &ArcStep> { self.steps.iter() }
    pub fn journal(&self) -> impl Iterator<Item = &JournalMessage> { self.journal.iter().map(|&(mission, message)| &self.rows[mission].messages[message]) }
}

#[cfg(test)] mod tests;
