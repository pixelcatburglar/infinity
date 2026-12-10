//! Immutable legacy task-tracker definitions compiled once at startup.
//! Mirrors `monolith_task_tracker/common/{achievementLoader,task}.py` and
//! `fsdBuiltData/common/achievementEvents.py`. Definitions come from native
//! achievements and achievementevents rows; authoritative fact mapping comes
//! from original Lua policy. UUID achievements, rewards and mutable progress
//! are deliberately separate.
use std::collections::{BTreeMap, BTreeSet};
use anyhow::{ensure, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub event: String,
    pub target: i64,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Achievement {
    pub id: i64,
    pub enabled: bool,
    pub client: bool,
    /// Every condition must be fulfilled; an empty list is vacuously fulfilled.
    pub conditions: Vec<Condition>,
}

/// Generic authoritative fact measurement, selected by authored content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure { Count, Quantity, Cycles }

/// A compiled old statistic mapping. Selector dimensions are ANDed; values
/// within each dimension are ORed, and an empty dimension is unrestricted.
#[derive(Debug)]
pub struct ServerRule {
    pub kind: String,
    pub event: String,
    pub measure: Measure,
    pub type_ids: Vec<i32>,
    pub group_ids: Vec<i32>,
    pub exclude_group_ids: Vec<i32>,
    pub slot_flags: Vec<i32>,
    /// Matches an explicit source effect or a fitted type's static effects.
    pub effect_ids: Vec<i64>,
}

/// The sole process-lifetime projection; disabled definitions remain readable.
#[derive(Debug, Default)]
pub struct Definitions {
    achievements: BTreeMap<i64, Achievement>,
    client_events: BTreeSet<String>,
    server_rules: Vec<ServerRule>,
}

impl Definitions {
    pub fn from_compiled(achievements: Vec<Achievement>) -> Result<Self> {
        let mut definitions = Self::default();
        let mut server_events = BTreeSet::new();
        for achievement in achievements {
            ensure!(achievement.id > 0, "invalid legacy achievement ID");
            for condition in &achievement.conditions {
                ensure!(!condition.event.is_empty() && condition.target >= 0, "invalid legacy achievement condition");
                if achievement.client {
                    definitions.client_events.insert(condition.event.clone());
                } else {
                    server_events.insert(condition.event.clone());
                }
            }
            ensure!(definitions.achievements.insert(achievement.id, achievement).is_none(), "duplicate legacy achievement ID");
        }
        ensure!(definitions.client_events.is_disjoint(&server_events), "legacy event has conflicting client/server authority");
        Ok(definitions)
    }

    pub fn with_server_rules(mut self, rules: Vec<ServerRule>) -> Result<Self> {
        let server_events: BTreeSet<_> = self.achievements.values().filter(|a| !a.client)
            .flat_map(|a| a.conditions.iter().map(|c| c.event.as_str())).collect();
        let mut covered = BTreeSet::new();
        let mut identities = BTreeSet::new();
        for rule in &rules {
            ensure!(!rule.kind.is_empty() && server_events.contains(rule.event.as_str()), "invalid legacy server event mapping");
            ensure!(identities.insert((rule.kind.as_str(), rule.event.as_str())), "duplicate legacy server event mapping");
            ensure!(rule.type_ids.iter().chain(&rule.group_ids).chain(&rule.exclude_group_ids).all(|id| *id > 0)
                && rule.slot_flags.iter().all(|flag| *flag >= 0)
                && rule.effect_ids.iter().all(|id| *id > 0), "invalid legacy server event selector");
            covered.insert(rule.event.as_str());
        }
        for achievement in self.achievements.values().filter(|a| a.enabled && !a.client) {
            ensure!(achievement.conditions.iter().all(|c| covered.contains(c.event.as_str())), "unmapped enabled legacy server event");
        }
        self.server_rules = rules;
        Ok(self)
    }

    pub fn server_rules(&self) -> impl Iterator<Item = &ServerRule> { self.server_rules.iter() }

    pub fn get(&self, id: i64) -> Option<&Achievement> { self.achievements.get(&id) }
    pub fn iter(&self) -> impl Iterator<Item = &Achievement> { self.achievements.values() }
    /// The client loads disabled definitions too (`getDisabled=True`). This
    /// admission set does not decide whether an achievement may complete.
    pub fn client_event(&self, name: &str) -> bool { self.client_events.contains(name) }
}
