//! Shared immutable source fixture for real actor and scanner consumers.
use std::sync::Arc;
use crate::lua::content::sov_upgrades::{Definitions, Effect, UpgradeDefinition};
use crate::services::sov_upgrades::model::UpgradeEffectsSnapshot;

pub(crate) fn snapshot(system: i64, hub: i64, epoch: i64, revision: i64, effects: Vec<Effect>) -> UpgradeEffectsSnapshot {
    UpgradeEffectsSnapshot {
        system, hub, epoch, effects_revision: revision,
        definitions: Arc::new(Definitions { version: "system-source-fixture".into(), sources: Vec::new(), drone_regions: Vec::new(), drone_faction: 0,
            upgrades: vec![UpgradeDefinition { type_id: 1, power_required: 0, power_produced: 0,
                workforce_required: 0, workforce_produced: 0, fuel: Vec::new(),
                mutually_exclusive_group: None, effects }] }),
        online: vec![1], site_clocks: Vec::new(),
    }
}
