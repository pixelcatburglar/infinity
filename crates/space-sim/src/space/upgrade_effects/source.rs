//! Replace one committed system source and synchronously refresh resident fits.
//! The ownership epoch fences old hubs; the effects revision fences out-of-order
//! publications within that epoch, including empty withdrawals.
use std::sync::Arc;
use super::System;
use crate::services::sov_upgrades::model::UpgradeEffectsSnapshot;
use crate::lua::content::sov_upgrades::{Effect, SystemTarget};
use infinity_dogma::system::{SystemModifier, SystemTarget as Receiver};

pub(super) fn replace(system: &mut System, snapshot: UpgradeEffectsSnapshot) {
    if snapshot.system != system.system_id() { return; }
    if system.sovereignty.version.is_some_and(|(epoch, _)| snapshot.epoch < epoch
        || (snapshot.epoch == epoch && !snapshot.online.is_empty()
            && system.sovereignty.hub != Some(snapshot.hub))) { return; }
    if let Some(current) = &system.upgrade_effects.snapshot {
        if snapshot.epoch < current.epoch
            || (snapshot.epoch == current.epoch && (snapshot.hub != current.hub
                || snapshot.effects_revision <= current.effects_revision)) { return; }
    }
    let modifiers: Arc<[SystemModifier]> = snapshot.online.iter()
        .filter_map(|type_id| snapshot.definitions.upgrade(*type_id))
        .flat_map(|definition| &definition.effects)
        .filter_map(|effect| match effect {
            Effect::SystemModifier { attribute_id, operation, value, target } => Some(SystemModifier {
                attribute_id: *attribute_id, operation: *operation, value: *value,
                target: match target {
                    SystemTarget::Ship => Receiver::Ship,
                    SystemTarget::ShieldBooster => Receiver::ShieldBooster,
                    SystemTarget::ArmorRepairer => Receiver::ArmorRepairer,
                    SystemTarget::Overheat => Receiver::Overheat,
                    SystemTarget::WarpSpeed => Receiver::WarpSpeed,
                },
            }),
            _ => None,
        }).collect();
    system.upgrade_effects.modifiers = modifiers.clone();
    let items: Vec<_> = system.actor_combat.keys().copied().collect();
    for item in items { system.publish_system_modifiers(item, modifiers.clone()); }
    super::sites::replace(system, &snapshot);
    system.upgrade_effects.snapshot = Some(snapshot);
}
