//! Grade-aware skill snapshots preserve trained rows and combine capped levels
//! with active expert grants, mirroring `skillsvc.py` and `clone_grade_svc.py`.
//! Authority comes from the character/account snapshot; no training is mutated.
use infinity_storage::dao::skills::{expert_systems::ExpertSystem as Installation, training::Skill};
use infinity_storage::Executor;
use crate::call::{db_err, CallError};
use infinity_sde::Sde;
use std::collections::BTreeMap;

/// Captured clone authority; an absent account row remains unlimited Omega.
#[derive(Clone, Copy)]
pub struct CloneState {
    pub race_id: i32,
    pub clone_grade: i16,
    pub grace_until: Option<i64>,
}

impl Default for CloneState {
    fn default() -> Self {
        Self { race_id: 0, clone_grade: crate::subscriptions::OMEGA, grace_until: None }
    }
}

impl CloneState {
    pub fn effective_grade(self, at: i64) -> i16 {
        crate::subscriptions::effective_grade(&infinity_storage::dao::accounts::subscriptions::CloneGrade {
            user_id: 0, grade: self.clone_grade, omega_until: None,
            grace_until: self.grace_until, revision: 0,
        }, at)
    }

    pub fn from_character(row: &infinity_storage::dao::items::fit::snapshot::Character) -> Self {
        Self { race_id: row.race_id, clone_grade: row.clone_grade.unwrap_or(crate::subscriptions::OMEGA), grace_until: row.grace_until }
    }
}

/// Read clone authority without reading trained skills or installations.
pub async fn clone_state(ex: &(impl Executor + ?Sized), character: i64) -> Result<CloneState, CallError> {
    let row = infinity_storage::dao::items::fit::snapshot::character(ex, character, infinity_core::time::filetime_now(), true).await.map_err(db_err)?;
    Ok(CloneState::from_character(&row))
}

/// A persisted skill and its optional non-trained level contribution.
#[derive(Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub trained: Option<Skill>,
    pub virtual_level: Option<i32>,
    /// Grade-capped trained contribution, distinct from the persisted row.
    pub trained_level: i32,
}

impl SkillEntry {
    pub fn effective_level(&self) -> i32 {
        self.trained_level.max(self.virtual_level.unwrap_or(0))
    }
}

/// Skills observed at one point in time, ordered by type ID.
pub struct SkillSnapshot {
    entries: BTreeMap<i32, SkillEntry>,
}

impl SkillSnapshot {
    pub fn get(&self, type_id: i32) -> Option<&SkillEntry> {
        self.entries.get(&type_id)
    }

    pub fn level(&self, type_id: i32) -> i32 {
        self.get(type_id).map_or(0, SkillEntry::effective_level)
    }

    pub fn iter(&self) -> impl Iterator<Item = (i32, &SkillEntry)> {
        self.entries.iter().map(|(&type_id, entry)| (type_id, entry))
    }
}

/// Read and project the rows active at one captured FILETIME.
pub async fn snapshot_at(
    ex: &(impl Executor + ?Sized),
    sde: &Sde,
    character: i64,
    at: i64,
) -> Result<SkillSnapshot, CallError> {
    let row = infinity_storage::dao::items::fit::snapshot::character(ex, character, at, false).await.map_err(db_err)?;
    Ok(project_for_grade(&row.trained, &row.installations, sde, CloneState::from_character(&row), at))
}

/// Project persisted rows using a caller-provided expert-system definition lookup.
fn project_core<'a, Lookup>(
    trained: &[Skill],
    installations: &[Installation],
    lookup: Lookup,
    at: i64,
) -> SkillSnapshot
where
    Lookup: Fn(i32) -> Option<&'a [(i32, i32)]>,
{
    let mut entries: BTreeMap<i32, SkillEntry> = trained
        .iter()
        .cloned()
        .map(|skill| (skill.type_id, SkillEntry { trained_level: skill.level, trained: Some(skill), virtual_level: None }))
        .collect();
    for installation in installations {
        if installation.installed_at > at || at >= installation.expires_at {
            continue;
        }
        let Some(skills) = lookup(installation.type_id) else { continue };
        for &(type_id, level) in skills {
            let entry = entries.entry(type_id).or_insert_with(|| SkillEntry {
                trained: None,
                virtual_level: None,
                trained_level: 0,
            });
            entry.virtual_level = Some(entry.virtual_level.unwrap_or(0).max(level));
        }
    }
    SkillSnapshot { entries }
}

/// Project persisted rows and grants without querying or cloning static data.
pub fn project(
    trained: &[Skill],
    installations: &[Installation],
    sde: &Sde,
    at: i64,
) -> SkillSnapshot {
    project_core(&trained, &installations, |type_id| {
        sde.expert_systems.get(type_id).map(|definition| definition.skills.as_slice())
    }, at)
}

/// Apply clone caps only to trained contributions; expert grants remain usable.
pub fn project_for_grade(
    trained: &[Skill], installations: &[Installation], sde: &Sde,
    state: CloneState, at: i64,
) -> SkillSnapshot {
    let mut snapshot = project(trained, installations, sde, at);
    if state.effective_grade(at) == crate::subscriptions::ALPHA {
        for (&type_id, entry) in &mut snapshot.entries {
            entry.trained_level = entry.trained_level.min(sde.clone_grades.alpha_cap(state.race_id, type_id));
        }
    }
    snapshot
}

#[cfg(test)]
mod tests;
