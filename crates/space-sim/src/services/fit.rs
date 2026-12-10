//! Effective dogma attributes for characters, ships, fittings, skills, active
//! brain items, drones and explicitly supplied incoming projections. Modifier
//! rows and defaults come from the SDE; owned items and overrides come from the
//! game database. Mirrors `dogma/effects/modifiers.py`, `dogma/const.py`, and
//! `dogma/attributes/skillLevelAttribute.py`. Brain snapshots filter boosters
//! at the evaluation time and apply only selected chance effects; historical
//! snapshots cover rows still present, not removed items. Projection lifetime
//! and overload activation are not managed here; callers provide a fit snapshot.
//! Unpiloted hulls include their fittings, overrides and supplied projections
//! without pilot skills, brain items, controlled drones or active module state.
//! Skill effects with fittingUsageChance require loading and filtering
//! that attribute if such a skill appears in the SDE.
//! Passive skill effects use clone-capped trained levels and expert-only grants,
//! once per skill type. Raw training and clone authority stay in the character
//! domain, so Omega restoration never rewrites trained rows. The loader keeps
//! the raw installation and brain rows it already read; committed publishes
//! and real booster, expert and clone-grace deadlines replace this domain
//! without another query. Selected booster chance effects are never rerolled.
//! Committed fitting changes merge persisted fields into a current fit without
//! replacing its projections or runtime activation state. Timed runtime
//! modifier sources land per `(receiver, collection, source)` scalar and fold
//! through the evaluator like every other operand; their storage and the
//! aggregate fold live in `infinity_dogma::runtime`.
//! A hull's persisted unlimited-cargo mode is tracked separately from numeric
//! evaluation and only reaches the wire representation, never the quota math.
//! The twelve damage resonance attributes are bounded below by
//! combat.resonance_floor at the public value boundary only when the attribute
//! has an authored source; operand reads through modifier_value and the memo
//! keep raw guarded results, and absent nodes or attributes stay zero.
//! A running adaptive armor hardener keeps its adapted operand profile as a
//! transient fit overlay (`infinity_dogma::reactive_armor`); it is cleared by module
//! removal, offline, inactive or a committed replacement.
//! Dynamic item raw factors are retained alongside the nodes and evaluated by
//! the shared item-info policy. Character rebuilds also replace these bases;
//! unpiloted snapshots use skill level zero and keep independent condition.


pub(crate) mod attributes;
pub(crate) mod cargo;
pub(crate) mod character;
pub(crate) mod fighters;
pub(crate) mod loading;
mod dynamic_items;

use infinity_service::call::{db_err, CallError};
use infinity_dogma::{Key, Location, Node};
use infinity_dogma::runtime::RuntimeModifierSource;
use infinity_core::consts::{CATEGORY_DRONE, CATEGORY_SHIP};
use infinity_sde::Sde;
use std::collections::HashMap;
use std::sync::Arc;
use infinity_storage::dao::items::fit as fit_dao;
use crate::db::Db;



/// A ship or character and the items that modify it.
pub struct Fit {
    pub(crate) dogma: infinity_dogma::Evaluator,
    projection_revision: Option<u64>,
    drone_projection_revision: Option<u64>,
    character: Option<character::CharacterInputs>,
    character_at: i64,
    charge_incarnations: HashMap<i64, u64>,
    loaded_seeds: Vec<crate::space::combat::loaded::LoadedSeed>,
    pub(crate) cycle_cargo: crate::space::combat::cargo::Resident,
    module_flags: HashMap<i64, i32>,
    bank_masters: HashMap<i64, i64>,
    dynamic_items: dynamic_items::Inputs,
}

impl Fit {

    /// Load a fit outside space, without incoming projections.
    pub async fn load(db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, char_id: i64, ship: i64) -> Result<Fit, CallError> {
        Self::load_projected(db, sde, char_id, ship, Vec::new()).await
    }

    /// Load a fitted hull without any pilot, skills, brain or controlled drones.
    pub(crate) async fn load_unpiloted(db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, ship: i64) -> Result<Fit, CallError> {
        Self::load_unpiloted_projected(db, sde, ship, Vec::new()).await
    }

    /// Load an unpiloted fitted hull with explicit incoming projections.
    pub(crate) async fn load_unpiloted_projected(db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, ship: i64, projections: Vec<super::effects::projection::Projection>) -> Result<Fit, CallError> {
        Self::load_at(db, sde, None, ship, projections, infinity_core::time::filetime_now(), None, None, Vec::new()).await
    }


    /// Snapshot incoming effects from the live system before loading the fit.
    pub(crate) async fn load_in_space(db: &(impl infinity_storage::Executor + ?Sized), world: &crate::space::World, system: i64, char_id: i64, ship: i64) -> Result<Fit, CallError> {
        let (projections, revision, runtime_sources, system_modifiers) = world.with(system, move |s|
            (s.projections_on(ship), s.projection_revision(ship),
                s.runtime_sources_anchored(ship, s.ball(ship).and_then(|ball| ball.char_id)),
                s.upgrade_modifiers())).await
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("system actor stopped")))?;
        let mut fit = Self::load_projected_with_runtime(db, world.sde().clone(), char_id, ship, projections, runtime_sources).await?;
        fit.dogma.replace_system_modifiers(system_modifiers);
        fit.projection_revision = Some(revision);
        Ok(fit)
    }

    /// Revision of the actor snapshot, or None for a non-space fit.
    pub(crate) fn projection_revision(&self) -> Option<u64> { self.projection_revision }

    /// A permanent system source shares the actor's external-input revision
    /// with projections, so a cold reader cannot authorize a stale warp.
    pub(crate) fn replace_system_modifiers(&mut self,
        modifiers: Arc<[infinity_dogma::system::SystemModifier]>, revision: u64) -> bool {
        self.projection_revision = Some(revision);
        self.dogma.replace_system_modifiers(modifiers)
    }

    /// Construct an unpiloted space type using the same projection evaluator.
    pub(crate) fn for_space_type(sde: Arc<Sde>, type_id: i32, projections: Vec<super::effects::projection::Projection>) -> Fit {
        let mut nodes = HashMap::new();
        nodes.insert(Key::Ship, Node {
            type_id, data_position: sde.types.position(type_id), location: Location::Space,
            online: true, active: false, overloaded: false, projected_effect: None, projection_resistance_attribute: None, receiver: None,
            charge_type: None, level: None, overrides: Vec::new(), cargo_unlimited: false, charge_values: Vec::new(),
        });
        let mut dogma = infinity_dogma::Evaluator::new(sde, nodes, None);
        Self::insert_projections(&mut dogma, Key::Ship, projections);
        Fit { dogma, projection_revision: None, drone_projection_revision: None, character: None, character_at: 0, charge_incarnations: HashMap::new(), loaded_seeds: Vec::new(), cycle_cargo: Default::default(), module_flags: HashMap::new(), bank_masters: HashMap::new(), dynamic_items: HashMap::new() }
    }

    fn insert_projections(dogma: &mut infinity_dogma::Evaluator, receiver: Key, projections: Vec<super::effects::projection::Projection>) {
        for p in projections {
            let mut values = p.values;
            values.sort_by_key(|v| v.0);
            let mut charge_values = p.charge_values;
            charge_values.sort_by_key(|v| v.0);
            let mut key = p.source.item_id();
            while dogma.nodes().contains_key(&Key::Projected(key)) { key = key.wrapping_add(1); }
            dogma.insert_node(Key::Projected(key), Node {
                type_id: p.source_type, data_position: dogma.sde.types.position(p.source_type),
                location: Location::Space, online: true, active: true, overloaded: false,
                projected_effect: Some(p.effect_id), projection_resistance_attribute: p.resistance_attribute, receiver: Some(receiver), charge_type: p.charge_type, level: None, overrides: values, cargo_unlimited: false, charge_values,
            });
        }
    }

    /// Load the fit and explicit source-effective incoming projected effects.
    pub(crate) async fn load_projected(db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, char_id: i64, ship: i64, projections: Vec<super::effects::projection::Projection>) -> Result<Fit, CallError> {
        Self::load_projected_with_runtime(db, sde, char_id, ship, projections, Vec::new()).await
    }

    /// The same load with the resident runtime modifier sources captured at
    /// the actor alongside the projections.
    async fn load_projected_with_runtime(
        db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, char_id: i64, ship: i64,
        projections: Vec<super::effects::projection::Projection>,
        runtime_sources: Vec<RuntimeModifierSource>,
    ) -> Result<Fit, CallError> {
        Self::load_at(db, sde, Some(char_id), ship, projections, infinity_core::time::filetime_now(), None, None, runtime_sources).await
    }

    /// Load a character-only snapshot at an explicit FILETIME.
    pub async fn load_character_at(db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, char_id: i64, at: i64) -> Result<Fit, CallError> {
        Self::load_at(db, sde, Some(char_id), 0, Vec::new(), at, None, None, Vec::new()).await
    }

    /// Evaluate a character fit from supplied trained rows and expert grants.
    pub(crate) async fn load_character_with_skills_at(
        db: &(impl infinity_storage::Executor + ?Sized),
        sde: Arc<Sde>,
        char_id: i64,
        at: i64,
        skills: &[infinity_storage::dao::skills::training::Skill],
        installations: &[infinity_storage::dao::skills::expert_systems::ExpertSystem],
    ) -> Result<Fit, CallError> {
        Self::load_at(db, sde, Some(char_id), 0, Vec::new(), at, Some(skills), Some(installations), Vec::new()).await
    }


    /// Include a prospective fitted item with its persisted dogma overrides.
    pub(crate) async fn include_module(&mut self, db: &(impl infinity_storage::Executor + ?Sized), item: i64, type_id: i32) -> Result<(), CallError> {
        if self.dogma.nodes().contains_key(&Key::Module(item)) { return Ok(()); }
        let mut overrides: Vec<_> = infinity_storage::dao::items::dogma::overrides_for(db, &[item]).await.map_err(db_err)?
            .into_iter().map(|r| (r.attribute_id, r.value)).collect();
        overrides.sort_by_key(|v| v.0);
        self.dogma.insert_node(Key::Module(item), Node {
            type_id, data_position: self.dogma.sde.types.position(type_id), location: Location::Ship,
            online: false, active: false, overloaded: false, projected_effect: None, projection_resistance_attribute: None, receiver: None,
            charge_type: None, level: None, overrides, cargo_unlimited: false, charge_values: Vec::new(),
        });
        self.load_dynamic_items(db, &[(Key::Module(item), item)]).await?;
        infinity_core::poison::lock_or_exit(self.dogma.memo.get_mut()).clear();
        Ok(())
    }



    pub(crate) fn replace_projections_for(&mut self, receiver: Key, projections: Vec<super::effects::projection::Projection>, revision: Option<u64>) {
        self.dogma.retain_nodes(|key, node| !matches!(key, Key::Projected(_)) || node.receiver != Some(receiver));
        Self::insert_projections(&mut self.dogma, receiver, projections);
        match receiver {
            Key::Ship => self.projection_revision = revision,
            Key::Drone(_) => self.drone_projection_revision = revision,
            _ => {}
        }
        infinity_core::poison::lock_or_exit(self.dogma.memo.get_mut()).clear();
    }


    /// Load the selected character ship and one owned drone, including launched drones.
    pub(crate) async fn drone(db: &Db, sde: Arc<Sde>, char_id: i64, drone_item: i64) -> Result<Fit, CallError> {
        let ship = infinity_storage::dao::characters::selection::ship_id(db, char_id).await.map_err(db_err)?
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("character has no selected ship")))?;
        Self::load_drone(db, sde, char_id, ship, drone_item, Vec::new(), Vec::new()).await
    }

    /// Snapshot both receiving objects before loading their owner fit.
    pub(crate) async fn drone_in_space(db: &Db, world: &crate::space::World, system: i64, char_id: i64, drone_item: i64) -> Result<Fit, CallError> {
        let ship = infinity_storage::dao::characters::selection::ship_id(db, char_id).await.map_err(db_err)?
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("character has no selected ship")))?;
        let (ship_projections, ship_revision, drone_projections, drone_revision, runtime_sources) = world.with(system, move |s| {
            let mut sources = s.runtime_sources_anchored(ship, s.ball(ship).and_then(|b| b.char_id));
            sources.extend(s.runtime_sources_anchored(drone_item, None));
            (s.projections_on(ship), s.projection_revision(ship), s.projections_on(drone_item), s.projection_revision(drone_item), sources)
        }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("system actor stopped")))?;
        let mut fit = Self::load_drone_with_runtime(db, world.sde().clone(), char_id, ship, drone_item, ship_projections, drone_projections, runtime_sources).await?;
        fit.projection_revision = Some(ship_revision);
        fit.drone_projection_revision = Some(drone_revision);
        Ok(fit)
    }

    /// Revision of the drone projection snapshot, if present.
    pub(crate) fn drone_projection_revision(&self) -> Option<u64> { self.drone_projection_revision }

    pub(crate) async fn load_drone(db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, char_id: i64, ship: i64, drone_item: i64,
        ship_projections: Vec<super::effects::projection::Projection>, drone_projections: Vec<super::effects::projection::Projection>) -> Result<Fit, CallError> {
        Self::load_drone_with_runtime(db, sde, char_id, ship, drone_item, ship_projections, drone_projections, Vec::new()).await
    }

    async fn load_drone_with_runtime(db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, char_id: i64, ship: i64, drone_item: i64,
        ship_projections: Vec<super::effects::projection::Projection>, drone_projections: Vec<super::effects::projection::Projection>,
        runtime_sources: Vec<RuntimeModifierSource>) -> Result<Fit, CallError> {
        Self::load_owned_space_child(db, sde, char_id, ship, drone_item, CATEGORY_DRONE, ship_projections, drone_projections, runtime_sources).await
    }

    /// Load one owned space child of `category` onto its owner's ship fit.
    /// Drones pass category 18. A fighter passes category 87 and is not a drone record.
    async fn load_owned_space_child(db: &(impl infinity_storage::Executor + ?Sized), sde: Arc<Sde>, char_id: i64, ship: i64, child: i64, category: i32,
        ship_projections: Vec<super::effects::projection::Projection>, child_projections: Vec<super::effects::projection::Projection>,
        runtime_sources: Vec<RuntimeModifierSource>) -> Result<Fit, CallError> {
        use infinity_storage::dao::items::loading::{load_items, ItemQuery};
        let item = load_items(db, ItemQuery::Id(child)).await.map_err(db_err)?
            .into_iter().find(|item| item.owner_id == char_id && sde.types.get(item.type_id).and_then(|d| d.category_id) == Some(category))
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("owned space child not found")))?;
        let mut fit = Self::load_projected_with_runtime(db, sde, char_id, ship, ship_projections, runtime_sources).await?;
        let overrides = infinity_storage::dao::items::dogma::overrides_for(db, &[child]).await.map_err(db_err)?
            .into_iter().map(|r| (r.attribute_id, r.value)).collect();
        fit.dogma.include_drone(child, item.type_id, overrides);
        fit.load_dynamic_items(db, &[(Key::Drone(child), child)]).await?;
        Self::insert_projections(&mut fit.dogma, Key::Drone(child), child_projections);
        infinity_core::poison::lock_or_exit(fit.dogma.memo.get_mut()).clear();
        Ok(fit)
    }

}



#[cfg(all(test, feature = "tests-effects"))] mod tests;
