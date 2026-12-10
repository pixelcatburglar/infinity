//! Character-domain inputs of a fit: the character attribute row, trained
//! skills, clone authority, expert-system installations and brain items with their real
//! deadlines. These rows are captured once by the cold loader and carried by
//! the live fit so its actor can replace the whole domain on a committed
//! publish or let clone grace, timed boosters and expert grants expire in place, without
//! another database read. Ship, module, charge, condition, runtime and
//! projection state is not part of this domain. Expiry is the in-actor
//! equivalent of the loader's as-of filtering: it never deletes items, grants
//! skills or rerolls booster chance effects, and a late publish can never
//! resurrect a deadline that already passed. `OwnerInputs` packages the whole
//! owner domain (ship, module, charge and ship-bound projection nodes plus
//! the raw character rows at their watermark) for the cold drone handoff; a
//! deadline already past inside a package expires at the receiving gate's
//! captured FILETIME instead of resurrecting until a timer fires. The
//! package also carries the owner's runtime modifier source scalars so a
//! drone's copied owner domain keeps the ship's live buffs.

use super::Fit;
use infinity_dogma::{chance_enabled, Key, Location, Node, EFFECT_CATEGORY_PASSIVE};
use infinity_dogma::runtime::{RuntimeModifierSource, RuntimeReceiverKey};
use infinity_storage::dao::items::brain::BrainItem;
use infinity_storage::dao::skills::{expert_systems::ExpertSystem as Installation, training::Skill};
use infinity_core::consts::{dogma::ATTR_SKILL_POINTS, dogma::ATTR_SKILL_TIME_CONSTANT, dogma::EFFECT_SKILL,
    FLAG_BOOSTER, FLAG_IMPLANT, TYPE_CHARACTER};
use std::sync::Arc;

/// One brain item row and its persisted dogma overrides, kept for re-evaluation.
#[derive(Clone)]
pub(crate) struct BrainInput {
    pub(crate) item: BrainItem,
    pub(crate) overrides: Vec<(i32, f64)>,
}

/// The complete character domain of a fit, captured at one FILETIME.
///
/// A full publish replaces every `Char`/`Skill`/`Implant`/`Booster` node,
/// selected chance effects and the passive modifier index; items absent here
/// are removed. `Default` is the empty domain used to detach an owner.
#[derive(Clone, Default)]
pub(crate) struct CharacterInputs {
    /// FILETIME the rows were read and projected at.
    pub(crate) at: i64,
    pub(crate) clone_state: infinity_service::skills::CloneState,
    /// Sorted base/override attribute rows of the character node.
    pub(crate) attributes: Option<Vec<(i32, f64)>>,
    pub(crate) trained: Vec<Skill>,
    pub(crate) installations: Vec<Installation>,
    pub(crate) brain: Vec<BrainInput>,
}

impl CharacterInputs {
    /// Deadlines that can still change this domain after `at`.
    fn deadlines(&self, at: i64) -> impl Iterator<Item = i64> + '_ {
        self.brain.iter()
            .flat_map(|brain| [brain.item.activated_at, brain.item.expires_at])
            .chain(self.installations.iter().flat_map(|i| [Some(i.installed_at), Some(i.expires_at)]))
            .chain([self.clone_state.grace_until.filter(|_| self.clone_state.clone_grade == infinity_service::subscriptions::OMEGA)])
            .flatten()
            .filter(move |deadline| *deadline > at)
    }
}

impl Fit {
    /// The retained raw character rows of this fit, or the empty domain.
    pub(crate) fn character_inputs(&self) -> CharacterInputs {
        self.character.clone().unwrap_or_default()
    }

    /// Whether a booster of `type_id` was active in the retained character
    /// domain at `at` (FILETIME): its half-open activation window
    /// `[activated_at, expires_at)` must contain `at`. The tactical recloner
    /// mapper is such a booster, so a lethal instant before activation or at
    /// expiry does not qualify. An implant never answers yes.
    pub(crate) fn active_booster_at(&self, type_id: i32, at: i64) -> bool {
        self.character.as_ref().is_some_and(|inputs| inputs.brain.iter().any(|brain|
            brain.item.type_id == type_id
                && brain.item.flag_id == FLAG_BOOSTER
                && brain.item.activated_at.is_some_and(|activated| activated <= at)
                && brain.item.expires_at.is_some_and(|expires| expires > at)))
    }

    /// Replace the complete character domain, keeping the evaluation watermark
    /// monotone so stale publishes cannot resurrect expired deadlines.
    pub(crate) fn apply_character_inputs(&mut self, inputs: &CharacterInputs) {
        self.character_at = self.character_at.max(inputs.at);
        self.character = Some(inputs.clone());
        let at = self.character_at;
        self.rebuild_character_domain(at);
    }

    /// Earliest pending booster, expert-system or clone-grace deadline.
    pub(crate) fn next_character_expiry(&self) -> Option<i64> {
        self.character.as_ref()?.deadlines(self.character_at).min()
    }

    /// Re-evaluate the character domain at `at`; true when a deadline crossed
    /// and the domain actually changed. Watermark still advances on misses so
    /// stale writes never resurrect expired rows.
    pub(crate) fn expire_character_inputs(&mut self, at: i64) -> bool {
        if self.character.is_none() || at <= self.character_at { return false; }
        if self.next_character_expiry().is_none_or(|deadline| deadline > at) {
            self.character_at = at;
            return false;
        }
        self.character_at = at;
        self.rebuild_character_domain(at);
        true
    }

    /// Rebuild every character node, chance selection and passive index from the
    /// retained rows, evaluated as of `at`. This is the same construction the
    /// cold loader used; only the evaluation time differs.
    pub(super) fn rebuild_character_domain(&mut self, at: i64) {
        self.dogma.retain_nodes(|key, _| !matches!(key, Key::Char | Key::Skill(_) | Key::Implant(_) | Key::Booster(_)));
        self.dogma.selected_effects.clear();
        self.dogma.passive_modifiers.clear();
        self.dogma.passive_by_attribute.clear();
        let Some(inputs) = self.character.clone() else {
            infinity_core::poison::lock_or_exit(self.dogma.memo.get_mut()).clear();
            self.rebuild_dynamic_items();
            return;
        };
        let node = |sde: &infinity_sde::Sde, type_id, level, overrides| Node {
            type_id, data_position: sde.types.position(type_id), location: Location::Char,
            online: true, active: false, overloaded: false, projected_effect: None, projection_resistance_attribute: None, receiver: None,
            charge_type: None, level, overrides, cargo_unlimited: false, charge_values: Vec::new(),
        };
        if let Some(attributes) = inputs.attributes {
            self.dogma.insert_node(Key::Char, node(&self.dogma.sde, TYPE_CHARACTER, None, attributes));
        }
        let snapshot = infinity_service::skills::project_for_grade(&inputs.trained, &inputs.installations, &self.dogma.sde, inputs.clone_state, at);
        let mut skill_effects = Vec::new();
        for (type_id, entry) in snapshot.iter() {
            let rank = self.dogma.sde.types.get(type_id).and_then(|d| d.fit_attribute(ATTR_SKILL_TIME_CONSTANT)).unwrap_or(0.0);
            let trained_points = entry.trained.as_ref().map_or(0, |skill| skill.skill_points);
            let trained_level = infinity_social::skills::formulas::level_from_points(trained_points, rank);
            let level = entry.effective_level();
            let points = if entry.virtual_level.is_some_and(|virtual_level| virtual_level > trained_level) {
                trained_points.max(infinity_social::skills::formulas::sp_for_level(rank, i64::from(level)))
            } else {
                trained_points
            };
            self.dogma.insert_node(Key::Skill(type_id), node(&self.dogma.sde, type_id, Some(level), vec![(ATTR_SKILL_POINTS, points as f64)]));
            if level <= 0 { continue; }
            if let Some(data) = self.dogma.sde.types.get(type_id) {
                for effect_entry in data.effects() {
                    if effect_entry.effect_id == EFFECT_SKILL { continue; }
                    if self.dogma.sde.dogma.effect(effect_entry.effect_id).is_some_and(|effect|
                        effect.effect_category.unwrap_or(0) == EFFECT_CATEGORY_PASSIVE
                        && chance_enabled(&self.dogma.selected_effects, Key::Skill(type_id), data, effect)) {
                        skill_effects.push((type_id, effect_entry.effect_id));
                    }
                }
            }
        }
        for brain in inputs.brain {
            // The same half-open window the loader's DAO query applies.
            if brain.item.flag_id == FLAG_BOOSTER
                && !(brain.item.activated_at.is_none_or(|activated| activated <= at)
                    && brain.item.expires_at.is_none_or(|expires| expires > at)) {
                continue;
            }
            let key = if brain.item.flag_id == FLAG_IMPLANT { Key::Implant(brain.item.item_id) } else { Key::Booster(brain.item.item_id) };
            self.dogma.insert_node(key, node(&self.dogma.sde, brain.item.type_id, None, brain.overrides));
            if let Some(mut ids) = brain.item.effect_ids {
                ids.sort_unstable();
                self.dogma.selected_effects.insert(brain.item.item_id, ids);
            }
        }
        skill_effects.sort_unstable();
        for (id, effect_id) in skill_effects {
            let Some(effect) = self.dogma.sde.dogma.effect(effect_id) else { continue };
            for (position, modifier) in effect.modifiers().iter().enumerate() {
                self.dogma.passive_by_attribute.entry(modifier.modified).or_default().push(self.dogma.passive_modifiers.len());
                self.dogma.passive_modifiers.push((Key::Skill(id), effect_id, position));
            }
        }
        self.rebuild_dynamic_items();
        infinity_core::poison::lock_or_exit(self.dogma.memo.get_mut()).clear();
    }

    /// Detach the owner domain of an owned drone, keeping its own node,
    /// overrides and incoming projections. Used when control or ownership ends.
    pub(crate) fn strip_to_own_drone(&mut self, drone: i64) {
        let own = Key::Drone(drone);
        self.dogma.retain_nodes(|key, node| *key == own
            || matches!(key, Key::Projected(_) if node.receiver == Some(own)));
        self.dogma.retain_runtime_sources(|r| matches!(r, RuntimeReceiverKey::Drone { drone: d, .. } if d == drone));
        self.character = None;
        self.character_at = 0;
        self.charge_incarnations.clear();
        self.dogma.selected_effects.clear();
        self.dogma.passive_modifiers.clear();
        self.dogma.passive_by_attribute.clear();
        self.dogma.ship_id = None;
        self.dynamic_items.retain(|key, _| *key == own);
        self.rebuild_dynamic_items();
        self.projection_revision = None;
        infinity_core::poison::lock_or_exit(self.dogma.memo.get_mut()).clear();
    }

    /// The owner domain of this fit's own ship: raw character rows at their
    /// watermark plus the ship, module, charge and incoming ship-projection
    /// nodes as evaluated at the source gate. Returns None when this fit does
    /// not own a ship node (drones, type-only and unpiloted snapshots).
    pub(crate) fn owner_inputs(&self) -> Option<OwnerInputs> {
        if !self.dogma.nodes().contains_key(&Key::Ship) { return None; }
        let mut nodes: Vec<(Key, Node)> = self.dogma.nodes().iter()
            .filter(|(key, node)| matches!(key, Key::Ship | Key::Module(_) | Key::Charge(_))
                || matches!(key, Key::Projected(_) if node.receiver == Some(Key::Ship)))
            .map(|(key, node)| (*key, node.clone()))
            .collect();
        nodes.sort_unstable_by_key(|(key, _)| *key);
        Some(OwnerInputs {
            ship: self.dogma.ship_id?,
            character: self.character.clone().unwrap_or_default(),
            character_at: self.character_at,
            nodes,
            dynamic_items: self.dynamic_items.iter().filter(|(key, _)| matches!(key, Key::Ship | Key::Module(_) | Key::Charge(_)))
                .map(|(&key, metadata)| (key, Arc::clone(metadata))).collect(),
            projection_revision: self.projection_revision,
            runtime_sources: self.dogma.runtime_modifier_sources().iter().copied()
                .filter(|s| !matches!(s.receiver, RuntimeReceiverKey::Drone { .. }))
                .collect(),
        })
    }

    /// Replace this fit's owner domain with a published package. The old
    /// ship's nodes and its incoming projections disappear entirely; the
    /// receiver's own drone node, overrides, drone-bound projections and
    /// drone projection revision are untouched. Charge nodes arrive with
    /// fresh incarnations: the source ship's tokens never leave it.
    pub(crate) fn apply_owner_inputs(&mut self, inputs: &OwnerInputs) {
        self.dogma.retain_nodes(|key, node| !matches!(key, Key::Ship | Key::Module(_) | Key::Charge(_))
            && !matches!(key, Key::Projected(_) if node.receiver == Some(Key::Ship)));
        self.dynamic_items.retain(|key, _| !matches!(key, Key::Ship | Key::Module(_) | Key::Charge(_)));
        self.dynamic_items.extend(inputs.dynamic_items.iter().map(|(&key, metadata)| (key, Arc::clone(metadata))));
        for (key, node) in &inputs.nodes {
            if let Key::Charge(module) = key {
                self.charge_incarnations.insert(*module, crate::space::targeting::next_generation());
            }
            self.dogma.insert_node(*key, node.clone());
        }
        self.charge_incarnations.retain(|module, _| self.dogma.nodes().contains_key(&Key::Charge(*module)));
        self.dogma.retain_runtime_sources(|r| matches!(r, RuntimeReceiverKey::Drone { .. }));
        for source in &inputs.runtime_sources {
            self.dogma.replace_runtime_modifier_source(*source);
        }
        self.dogma.ship_id = Some(inputs.ship);
        self.projection_revision = inputs.projection_revision;
        self.character = Some(inputs.character.clone());
        // The watermark stays monotone; a still-live caller expiry applies it
        // at the same captured FILETIME so a deadline in the package can never
        // resurrect into outputs before its timer.
        self.character_at = self.character_at.max(inputs.character_at);
        let at = self.character_at;
        self.rebuild_character_domain(at);
    }
}

/// One owner's complete ship and character domain, carried between systems.
///
/// The raw rows and nodes are the necessary per-recipient copies at this cold
/// handoff boundary, not a per-cycle whole-fit clone; a single Arc package can
/// serve every captured drone of the same owner.
pub(crate) struct OwnerInputs {
    /// The real ship item the package came from.
    pub(crate) ship: i64,
    character: CharacterInputs,
    character_at: i64,
    nodes: Vec<(Key, Node)>,
    dynamic_items: super::dynamic_items::Inputs,
    projection_revision: Option<u64>,
    /// The owner's Ship/Module/Character receiver scalars at package time.
    runtime_sources: Vec<RuntimeModifierSource>,
}

impl OwnerInputs {
    /// The borrowed modifier-source view a receiving fit snapshots before the
    /// package lands: the raw character domain, each node's
    /// `(type_id, charge_type, projected_effect)` descriptor, and the owner's
    /// runtime source scalars. Nodes and topology stay private; which
    /// modifiers actually run remains the receiving evaluator's call.
    pub(crate) fn notification_sources(&self) -> (
        &CharacterInputs,
        impl Iterator<Item = (i32, Option<i32>, Option<i32>)> + '_,
        &[RuntimeModifierSource],
    ) {
        (&self.character,
            self.nodes.iter().map(|(_, node)| (node.type_id, node.charge_type, node.projected_effect)),
            &self.runtime_sources)
    }
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
