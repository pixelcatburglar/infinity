//! Server-authored special crate rewards; these are not retail fitting or skill tables.
//! The crate controller consumes localization labels and icon paths. All asset and
//! skill references are validated against startup SDE. Unknown IDs have no fallback.
use std::collections::{BTreeMap, BTreeSet};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use infinity_core::consts::{CATEGORY_SHIP, CATEGORY_MODULE, CATEGORY_CHARGE, CATEGORY_SKILL, FLAG_HI_SLOT_FIRST, FLAG_MED_SLOT_FIRST, FLAG_FITTING_FIRST, dogma::{ATTR_HI_SLOTS, ATTR_MED_SLOTS, ATTR_LOW_SLOTS, ATTR_SKILL_TIME_CONSTANT, MAX_SKILL_LEVEL}};
use crate::types::Types;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rewards { pub fittings: BTreeMap<i32, Fitting>, pub skill_bundles: BTreeMap<i32, SkillBundle> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fitting { pub name: String, pub icon: String, pub ship_type_id: i32, pub insurance: Option<String>, pub modules: Vec<Module>, pub cargo: Vec<Cargo> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Module { pub type_id: i32, pub flag: i32 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cargo { pub type_id: i32, pub quantity: i64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillBundle { pub name: String, pub icon: String, pub skills: Vec<Skill> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skill { pub type_id: i32, pub level: i32 }

/// Client insuranceConst package labels, ordered by payout fraction.
pub const INSURANCE_PACKAGES: [&str; 6] = ["Basic", "Standard", "Bronze", "Silver", "Gold", "Platinum"];
/// Client ship fitting flags have eight slots per ordinary rack.
const RACK_SIZE: i32 = 8;
impl Rewards {
    pub(super) fn parse(text: &str, types: &Types) -> Result<Self> {
        let mut rewards: Self = serde_json::from_str(text).context("invalid authored crate rewards")?;
        let published = |id| types.get(id).filter(|ty| ty.published == Some(true)).with_context(|| format!("unpublished crate reward type {id}"));
        for (&id, fit) in &mut rewards.fittings {
            ensure!(id > 0 && !fit.name.is_empty() && !fit.icon.is_empty(), "invalid fitting metadata {id}");
            let hull = published(fit.ship_type_id)?;
            ensure!(hull.category_id == Some(CATEGORY_SHIP), "crate fitting hull is not a ship {id}");
            ensure!(fit.insurance.as_deref().is_none_or(|package| INSURANCE_PACKAGES.contains(&package)), "invalid crate insurance {id}");
            let mut slots = BTreeSet::new();
            for module in &fit.modules {
                ensure!(published(module.type_id)?.category_id == Some(CATEGORY_MODULE), "invalid fitting module {id}");
                let rack = [(FLAG_HI_SLOT_FIRST, ATTR_HI_SLOTS), (FLAG_MED_SLOT_FIRST, ATTR_MED_SLOTS), (FLAG_FITTING_FIRST, ATTR_LOW_SLOTS)]
                    .into_iter().find(|(first, _)| (*first..*first + RACK_SIZE).contains(&module.flag)).context("invalid crate module slot")?;
                ensure!(f64::from(module.flag - rack.0) < hull.attribute(rack.1).unwrap_or(0.0) && slots.insert(module.flag), "duplicate or unavailable fitting slot {id}");
            }
            for cargo in &fit.cargo {
                let ty = published(cargo.type_id)?;
                ensure!(cargo.quantity > 0 && ty.category_id == Some(CATEGORY_CHARGE) && ty.volume.is_some_and(|volume| volume.is_finite() && volume >= 0.0), "invalid fitting ammunition {id}");
            }
            let volume: f64 = fit.cargo.iter().map(|cargo| types.get(cargo.type_id).and_then(|ty| ty.volume).unwrap_or(0.0) * cargo.quantity as f64).sum();
            ensure!(volume <= hull.capacity.unwrap_or(0.0), "crate fitting exceeds cargo capacity {id}");
            fit.modules.sort_unstable_by_key(|module| module.flag);
        }
        for (&id, bundle) in &mut rewards.skill_bundles {
            ensure!(id > 0 && !bundle.name.is_empty() && !bundle.icon.is_empty() && !bundle.skills.is_empty(), "invalid skill bundle {id}");
            let mut skills = BTreeSet::new();
            for skill in &bundle.skills {
                let ty = published(skill.type_id)?;
                ensure!(ty.category_id == Some(CATEGORY_SKILL) && ty.attribute(ATTR_SKILL_TIME_CONSTANT).is_some_and(|rank| rank.is_finite() && rank > 0.0)
                    && (1..=MAX_SKILL_LEVEL).contains(&skill.level) && skills.insert(skill.type_id), "invalid crate skill {id}");
            }
            bundle.skills.sort_unstable_by_key(|skill| skill.type_id);
        }
        Ok(rewards)
    }
}
