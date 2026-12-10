//! Cold construction of a `Fit` from persisted hull, character and projection
//! rows. Typed item and character snapshots take at most two statements;
//! later evaluation and committed patches reuse the nodes this loader built.
//! Mirrors the same dogma sources as the parent fit module. Activation,
//! overload and projection lifetime stay with their callers: this loader only
//! snapshots the rows and runtime sets it is given. Cargo starts empty here;
//! real persistent-ship admission loads its recurring debit candidates.
//! Hidden flag156 rows are tactical-stance candidates: the exact hull's single
//! recognized mode loads as an offline `Key::Module` source whose passive
//! effects run; every other hidden row gets no node, charge slot or loaded
//! seed, and multiple recognized modes are an integrity error.

use super::{character, fit_dao, Fit, CATEGORY_DRONE, CATEGORY_SHIP}; use infinity_service::call::CallError;
use infinity_dogma::{Key, Location, Node};
use crate::services::{combat, effects}; use infinity_service::call::db_err;
use infinity_sde::ship_stances;
use infinity_sde::Sde;
use infinity_core::consts::FLAG_HIDDEN_MODIFIERS;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use infinity_dogma::runtime::RuntimeModifierSource;

impl Fit {
    pub(super) async fn load_at(
        db: &(impl infinity_storage::Executor + ?Sized),
        sde: Arc<Sde>,
        char_id: Option<i64>,
        ship: i64,
        projections: Vec<effects::projection::Projection>,
        at: i64,
        supplied_skills: Option<&[infinity_storage::dao::skills::training::Skill]>,
        supplied_installations: Option<&[infinity_storage::dao::skills::expert_systems::ExpertSystem]>,
        runtime_sources: Vec<RuntimeModifierSource>,
    ) -> Result<Fit, CallError> {
        let snapshot = fit_dao::snapshot::load(db, ship, char_id, at).await.map_err(db_err)?;
        let mut character_snapshot = if let Some(owner) = char_id {
            Some(fit_dao::snapshot::character(db, owner, at, supplied_skills.is_some()).await.map_err(db_err)?)
        } else { None };
        let ship_type = snapshot.ship_type;
        let (trained, installations) = if let Some(skills) = supplied_skills {
            (skills.to_vec(), supplied_installations.unwrap_or(&[]).to_vec())
        } else {
            character_snapshot.as_mut().map(|state| (std::mem::take(&mut state.trained), std::mem::take(&mut state.installations))).unwrap_or_default()
        };
        let modules = snapshot.modules;
        let charges = snapshot.charges;
        let pendings = snapshot.pending;
        let brain = snapshot.brain;
        let drones = snapshot.drones;
        let mut overrides: HashMap<i64, Vec<(i32, f64)>> = HashMap::new();
        let mut ship_cargo_unlimited = false;
        for (item_id, attribute_id, value, cargo_unlimited) in snapshot.overrides {
            if item_id == ship && attribute_id == infinity_core::consts::dogma::ATTR_CAPACITY {
                ship_cargo_unlimited = cargo_unlimited;
            }
            overrides.entry(item_id).or_default().push((attribute_id, value));
        }
        for values in overrides.values_mut() { values.sort_by_key(|entry| entry.0); }
        let character = if let (Some(char_id), Some(state)) = (char_id, character_snapshot.as_ref()) {
            let mut character: HashMap<i32, f64> = infinity_social::skills::attributes::base_character_attributes_from(&sde, char_id, state.bases.as_deref(), state.bloodline)?
                .into_iter().filter_map(|(attr, value)| i32::try_from(attr).ok().map(|attr| (attr, value))).collect();
            character.extend(overrides.remove(&char_id).unwrap_or_default());
            let mut character: Vec<_> = character.into_iter().collect();
            character.sort_by_key(|v| v.0);
            Some(character)
        } else { None };
        let active = if char_id.is_some() { combat::active_modules() } else { HashSet::new() };
        let overloaded = if char_id.is_some() { effects::heat::overloaded_modules() } else { HashSet::new() };
        let mut nodes = HashMap::new();
        let node = |type_id, location, online, active, level, overrides| Node {
            type_id, data_position: sde.types.position(type_id), location, online, active,
            overloaded: false, projected_effect: None, projection_resistance_attribute: None, receiver: None, charge_type: None, level, overrides, cargo_unlimited: false, charge_values: Vec::new(),
        };

        let mut ship_node = node(ship_type, Location::Space, true, false, None, overrides.remove(&ship).unwrap_or_default());
        ship_node.cargo_unlimited = ship_cargo_unlimited;
        nodes.insert(Key::Ship, ship_node);

        let mut module_by_flag = HashMap::new();
        let mut stance = None;
        for r in &modules {
            if r.flag_id == FLAG_HIDDEN_MODIFIERS {
                if ship_stances::stance_for_mode(ship_type, r.type_id).is_some() {
                    if stance.replace(r).is_some() {
                        return Err(CallError::Internal(anyhow::anyhow!("ship stance integrity violation: multiple recognized mode items")));
                    }
                }
                continue;
            }
            module_by_flag.insert(r.flag_id, r.item_id);
            let mut module = node(r.type_id, Location::Ship, r.online, char_id.is_some() && r.online && active.contains(&r.item_id), None, overrides.remove(&r.item_id).unwrap_or_default());
            module.overloaded = char_id.is_some() && r.online && overloaded.contains(&r.item_id);
            nodes.insert(Key::Module(r.item_id), module);
        }
        if let Some(mode) = stance {
            nodes.insert(Key::Module(mode.item_id), node(mode.type_id, Location::Ship, false, false, None, overrides.remove(&mode.item_id).unwrap_or_default()));
        }
        let mut charge_incarnations = HashMap::new();
        for r in &charges {
            if let Some(m) = module_by_flag.get(&r.flag_id) {
                nodes.insert(Key::Charge(*m), node(r.type_id, Location::Ship, true, false, None, Vec::new()));
                charge_incarnations.insert(*m, crate::space::targeting::next_generation());
            }
        }
        let brain_inputs: Vec<character::BrainInput> = brain.into_iter().map(|item| character::BrainInput {
            overrides: overrides.remove(&item.item_id).unwrap_or_default(),
            item,
        }).collect();
        for r in &drones {
            if sde.types.get(r.type_id).and_then(|d| d.category_id) == Some(CATEGORY_DRONE) {
                nodes.insert(Key::Drone(r.item_id), node(r.type_id, Location::Space, true, false, None, overrides.remove(&r.item_id).unwrap_or_default()));
            }
        }
        let character = char_id.map(|_| character::CharacterInputs {
            clone_state: character_snapshot.as_ref().map(infinity_service::skills::CloneState::from_character).unwrap_or_default(),
            at, attributes: character, trained, installations, brain: brain_inputs });
        let ship_id = (ship > 0 && sde.types.get(ship_type).and_then(|data| data.category_id) == Some(CATEGORY_SHIP)).then_some(ship);
        let charged: HashMap<i32, &infinity_storage::dao::items::charges::Charge> = charges.iter().map(|r| (r.flag_id, r)).collect();
        let loaded_seeds = modules.iter().filter_map(|m| {
            if m.flag_id == FLAG_HIDDEN_MODIFIERS { return None; }
            let charge = charged.get(&m.flag_id);
            (charge.is_some() || pendings.contains(&m.flag_id)).then_some(crate::space::combat::loaded::LoadedSeed {
                module: m.item_id, flag: m.flag_id, type_id: charge.map(|c| c.type_id),
                binding_owner: charge.and_then(|c| c.binding_owner),
                quantity: charge.map_or(0, |c| c.quantity), pending: pendings.contains(&m.flag_id) })
        }).collect();
        let module_flags = modules.iter().map(|module| (module.item_id, module.flag_id)).collect();
        let bank_masters = snapshot.banks;
        let cycle_cargo = Default::default();
        let dynamic_candidates: Vec<_> = std::iter::once((Key::Ship, ship))
            .chain(modules.iter().map(|item| (Key::Module(item.item_id), item.item_id)))
            .chain(drones.iter().map(|item| (Key::Drone(item.item_id), item.item_id)))
            .filter(|(key, _)| nodes.contains_key(key)).collect();
        let mut fit = Fit { dogma: infinity_dogma::Evaluator::new(sde, nodes, ship_id), projection_revision: None, drone_projection_revision: None, character, character_at: at, charge_incarnations, loaded_seeds, cycle_cargo, module_flags, bank_masters, dynamic_items: HashMap::new() };
        Self::insert_projections(&mut fit.dogma, Key::Ship, projections);
        fit.rebuild_character_domain(at);
        fit.load_dynamic_items(db, &dynamic_candidates).await?;
        fit.dogma.set_runtime_sources_sorted(runtime_sources);
        Ok(fit)
    }
}
