//! Effective skill snapshots combine persisted training with active expert grants.
use infinity_storage::dao::skills::{expert_systems::ExpertSystem as Installation, training::Skill};
use infinity_storage::Executor;
use crate::call::{db_err, CallError};
use infinity_sde::Sde;
use std::collections::BTreeMap;

/// A persisted skill and its optional non-trained level contribution.
#[derive(Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub trained: Option<Skill>,
    pub virtual_level: Option<i32>,
}

impl SkillEntry {
    pub fn effective_level(&self) -> i32 {
        self.trained.as_ref().map_or(0, |skill| skill.level)
            .max(self.virtual_level.unwrap_or(0))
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
    let (trained, installations) = tokio::try_join!(
        infinity_storage::dao::skills::training::current(ex, character),
        infinity_storage::dao::skills::expert_systems::active(ex, character, at),
    )
    .map_err(db_err)?;
    Ok(project_core(&trained, &installations, |type_id| {
        sde.expert_systems.get(type_id).map(|definition| definition.skills.as_slice())
    }, at))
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
        .map(|skill| (skill.type_id, SkillEntry { trained: Some(skill), virtual_level: None }))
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

#[cfg(test)]
mod tests;
