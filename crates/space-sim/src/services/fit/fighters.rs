//! Effective carrier fighter data from retained dogma.
//! Tube count and per-class slots come from the carrier's evaluated Fit, so
//! skills and modifiers already apply. A missing, non-finite or out-of-bounds
//! value refuses; there is no historical default count.
use infinity_sde::Sde;
use crate::services::fit::Fit;
use infinity_dogma::Key;
use crate::space::fighters::tubes::MAX_TUBES;
use infinity_core::consts::fighters::{GROUP_HEAVY_FIGHTER, GROUP_LIGHT_FIGHTER, GROUP_SUPPORT_FIGHTER};

/// Client `fighters.GetAbilityRearmPerChargeBonusTime`: Concord Carrier skill.
const CONCORD_CARRIER_SKILL: i32 = 76355;
/// SDE `fighterRearmTimePerChargeReduce`.
const REARM_REDUCTION_EFFECT: i32 = 11520;
/// SDE `fighterAbilityRearmTimePerChargeShipBonus`.
const REARM_SHIP_BONUS: i32 = 5322;
/// SDE `fighterAbilityRearmTimePerCharge`.
const REARM_PER_CHARGE: i32 = 5323;

/// Effective seconds for an authored slot, using the same rule for quotes and tube service.
pub(crate) fn rearm_seconds(sde: &Sde, fit: &infinity_dogma::Evaluator, fighter_type: i32, slot: &crate::lua::content::fighters::Slot) -> Option<f64> {
    slot.charges?;
    let base = slot.rearm_seconds.filter(|value| value.is_finite() && *value >= 0.0)?;
    let ship_type = fit.source_type(Key::Ship)?;
    let ship = sde.types.get(ship_type)?;
    let fighter = sde.types.get(fighter_type)?;
    let Some(bonus) = ship.attribute(REARM_SHIP_BONUS) else { return Some(base) };
    if !bonus.is_finite() { return None; }
    if !ship.effects().iter().any(|effect| effect.effect_id == REARM_REDUCTION_EFFECT) { return Some(base); }
    let effect = sde.dogma.effect(REARM_REDUCTION_EFFECT)?;
    let modifier = effect.modifiers().iter().find(|modifier| modifier.modifying == REARM_SHIP_BONUS
        && modifier.modified == REARM_PER_CHARGE && modifier.skill.is_some_and(|skill|
            infinity_core::consts::dogma::ATTR_REQUIRED_SKILLS.iter().any(|attr| fighter.attribute(*attr) == Some(f64::from(skill)))));
    let Some(modifier) = modifier else { return Some(base) };
    let skill_key = Key::Skill(CONCORD_CARRIER_SKILL);
    let level = if fit.source_type(skill_key).is_some() { fit.value(skill_key, infinity_core::consts::dogma::ATTR_SKILL_LEVEL) } else { 0.0 };
    if !level.is_finite() || level < 0.0 { return None; }
    let value = infinity_dogma::apply(base, &[(modifier.op, bonus * level, false)]);
    (value.is_finite() && value >= 0.0).then_some(value)
}

/// Load the owned fighter as a fitted child while retaining the carrier key.
pub(crate) async fn load_owned_child(
    db: &(impl infinity_storage::Executor + ?Sized), sde: std::sync::Arc<Sde>,
    owner: i64, ship: i64, squadron: i64,
    ship_projections: Vec<crate::services::effects::projection::Projection>,
    child_projections: Vec<crate::services::effects::projection::Projection>,
    runtime_sources: Vec<infinity_dogma::runtime::RuntimeModifierSource>,
) -> Result<(Fit, Key), infinity_service::call::CallError> {
    let fit = Fit::load_owned_space_child(db, sde, owner, ship, squadron,
        infinity_core::consts::CATEGORY_FIGHTER, ship_projections, child_projections, runtime_sources).await?;
    Ok((fit, Key::Drone(squadron)))
}

/// Load an uncontrolled fighter retained in space: the item owner's own
/// skills still apply, but no carrier hull fit or parent runtime sources are
/// inherited. A detached squadron never resurrects the old hull's bonuses.
pub(crate) async fn load_detached_child(
    db: &(impl infinity_storage::Executor + ?Sized), sde: std::sync::Arc<Sde>,
    owner: i64, squadron: i64,
    child_projections: Vec<crate::services::effects::projection::Projection>,
) -> Result<(Fit, Key), infinity_service::call::CallError> {
    use infinity_storage::dao::items::loading::{load_items, ItemQuery};
    let item = load_items(db, ItemQuery::Id(squadron)).await.map_err(infinity_service::call::db_err)?
        .into_iter().find(|item| item.owner_id == owner && sde.types.get(item.type_id).and_then(|d| d.category_id) == Some(infinity_core::consts::CATEGORY_FIGHTER))
        .ok_or_else(|| infinity_service::call::CallError::Internal(anyhow::anyhow!("detached space child not found")))?;
    let mut fit = Fit::load_character_at(db, sde, owner, infinity_core::time::filetime_now()).await?;
    let overrides = infinity_storage::dao::items::dogma::overrides_for(db, &[squadron]).await.map_err(infinity_service::call::db_err)?
        .into_iter().map(|r| (r.attribute_id, r.value)).collect();
    fit.dogma.include_drone(squadron, item.type_id, overrides);
    Fit::insert_projections(&mut fit.dogma, Key::Drone(squadron), child_projections);
    infinity_core::poison::lock_or_exit(fit.dogma.memo.get_mut()).clear();
    Ok((fit, Key::Drone(squadron)))
}

/// The three carrier runtime classes. Structures are outside this runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FighterClass {
    Light,
    Support,
    Heavy,
}

impl FighterClass {
    pub(crate) const ALL: [Self; 3] = [Self::Light, Self::Support, Self::Heavy];

    pub(crate) fn as_str(self) -> &'static str {
        match self { Self::Light => "LIGHT", Self::Support => "SUPPORT", Self::Heavy => "HEAVY" }
    }

    /// Carrier dogma attribute naming this class's slot count.
    fn slot_attribute(self) -> &'static str {
        match self { Self::Light => "fighterLightSlots", Self::Support => "fighterSupportSlots", Self::Heavy => "fighterHeavySlots" }
    }
}

/// Effective carrier tube layout for one fitted hull.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CarrierTubes {
    /// `fighterTubes`: total launch tubes on the ship.
    pub tubes: usize,
    pub light: usize,
    pub support: usize,
    pub heavy: usize,
}

impl CarrierTubes {
    pub(crate) fn slots(&self, class: FighterClass) -> usize {
        match class { FighterClass::Light => self.light, FighterClass::Support => self.support, FighterClass::Heavy => self.heavy }
    }

    /// A class may load another squadron while its own slot quota is free.
    pub(crate) fn quota_free(&self, class: FighterClass, launched: usize) -> bool {
        launched < self.slots(class)
    }
}

/// One attribute value as a bounded non-negative integer.
fn count(sde: &Sde, fit: &infinity_dogma::Evaluator, name: &str) -> Option<usize> {
    let attribute = sde.dogma.attributes_by_name(name).next()?.attribute_id;
    let value = fit.value(Key::Ship, attribute);
    if !value.is_finite() || value < 0.0 || value.fract() != 0.0 || value > MAX_TUBES as f64 { return None; }
    Some(value as usize)
}

/// Carrier tube layout from the hull's effective dogma. All four counts are
/// required; an incomplete layout refuses the whole operation.
pub(crate) fn carrier_tubes(sde: &Sde, fit: &infinity_dogma::Evaluator) -> Option<CarrierTubes> {
    Some(CarrierTubes {
        tubes: count(sde, fit, "fighterTubes")?,
        light: count(sde, fit, FighterClass::Light.slot_attribute())?,
        support: count(sde, fit, FighterClass::Support.slot_attribute())?,
        heavy: count(sde, fit, FighterClass::Heavy.slot_attribute())?,
    })
}

/// Total fighter bay capacity of the fitted hull (`fighterCapacity`).
pub(crate) fn bay_capacity(sde: &Sde, fit: &infinity_dogma::Evaluator) -> Option<f64> {
    let attribute = sde.dogma.attributes_by_name("fighterCapacity").next()?.attribute_id;
    let value = fit.value(Key::Ship, attribute);
    (value.is_finite() && value >= 0.0).then_some(value)
}

/// Runtime class of one fighter type; other categories are not carriers here.
pub(crate) fn class_of(sde: &Sde, type_id: i32) -> Option<FighterClass> {
    match sde.types.get(type_id)?.group_id? {
        GROUP_LIGHT_FIGHTER => Some(FighterClass::Light),
        GROUP_SUPPORT_FIGHTER => Some(FighterClass::Support),
        GROUP_HEAVY_FIGHTER => Some(FighterClass::Heavy),
        _ => None,
    }
}

/// Airframes one squadron of this type may hold (`fighterSquadronMaxSize`).
/// The member schema allows ordinals below twelve, so that is the hard bound.
pub(crate) fn squadron_size(sde: &Sde, type_id: i32) -> Option<usize> {
    const MAX_SQUADRON: f64 = 12.0;
    let attribute = sde.dogma.attributes_by_name("fighterSquadronMaxSize").next()?.attribute_id;
    let value = sde.types.attribute(type_id, attribute)?;
    if !value.is_finite() || value < 1.0 || value.fract() != 0.0 || value > MAX_SQUADRON { return None; }
    Some(value as usize)
}
