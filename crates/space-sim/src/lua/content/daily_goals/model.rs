//! Typed, immutable daily content and its SDE references.
//! The client contribution configuration is described by `dailygoals/client/utils.py`.
//! Activation validates SDE references; retained content keeps its original references.
use std::collections::HashSet;
use anyhow::{ensure, Context};
use serde::Deserialize;
use infinity_social::daily_goals::model::{Definitions, Template, Career, Category, Reward, Matcher, Method, CombatEntry};
use infinity_sde::Sde;

/// Bound on authored collections and policy plans, independent of gameplay targets.
const MAX_ENTRIES: usize = 64;

/// Reference validation is performed at activation, not against a later SDE on reopen.
#[derive(Clone, Copy)]
pub(in crate::lua::content) enum ValidationContext<'a> { Activation(&'a Sde), Retained }


#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthoredDefinitions {
    version: String,
    source: String,
    ordinary: Vec<AuthoredTemplate>,
    slot_pools: Vec<Vec<String>>,
    bonus: AuthoredTemplate,
    monthly_base: Vec<AuthoredTemplate>,
    monthly_omega: Vec<AuthoredTemplate>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthoredTemplate {
    category: Option<Category>,
    omega_required: Option<bool>,
    key: String,
    target: u64,
    career: Career,
    method: Method,
    rewards: Vec<Reward>,
}

impl AuthoredTemplate {
    fn classify(self, category: Category, omega_required: bool) -> anyhow::Result<Template> {
        ensure!(self.category.is_none_or(|v| v == category) && self.omega_required.is_none_or(|v| v == omega_required), "contradictory template classification");
        Ok(Template { category, omega_required, key: self.key, target: self.target, career: self.career, method: self.method, rewards: self.rewards })
    }
}

pub(in crate::lua::content) fn parse(data: &[u8], version: &str, context: ValidationContext<'_>) -> anyhow::Result<Definitions> {
        let authored: AuthoredDefinitions = serde_json::from_slice(data).context("invalid daily content")?;
        let value = Definitions {
            version: authored.version, source: authored.source, slot_pools: authored.slot_pools,
            ordinary: authored.ordinary.into_iter().map(|t| t.classify(Category::Ordinary, false)).collect::<anyhow::Result<_>>()?,
            bonus: authored.bonus.classify(Category::Bonus, false)?,
            monthly_base: authored.monthly_base.into_iter().map(|t| t.classify(Category::Month, false)).collect::<anyhow::Result<_>>()?,
            monthly_omega: authored.monthly_omega.into_iter().map(|t| t.classify(Category::Month, true)).collect::<anyhow::Result<_>>()?,
        };
        ensure!(value.version == version && !value.source.is_empty(), "invalid daily identity");
        validate(&value, context)?;
        Ok(value)
    }

    /// The structural and reference checks for an already parsed model.
    /// `Activation` re-verifies producer and SDE references; a canonical build
    /// reused for a new current generation reruns it instead of reparsing.
pub(in crate::lua::content) fn validate(value: &Definitions, context: ValidationContext<'_>) -> anyhow::Result<()> {
        ensure!(!value.ordinary.is_empty() && value.ordinary.len() <= MAX_ENTRIES && value.slot_pools.len() == 3, "invalid ordinary pools");
        ensure!(value.monthly_base.len() == 4 && value.monthly_omega.len() == 4, "invalid monthly tracks");
        ensure!(value.monthly_base.iter().zip(&value.monthly_omega).all(|(a, b)| a.target == b.target) && value.monthly_base.windows(2).all(|w| w[0].target < w[1].target), "invalid monthly targets");
        ensure!(matches!(value.bonus.rewards.first(), Some(Reward::SkillPoints { .. })), "invalid bonus reward");
        let mut keys = HashSet::new();
        for t in value.ordinary.iter().chain(std::iter::once(&value.bonus)).chain(&value.monthly_base).chain(&value.monthly_omega) {
            ensure!(!t.key.is_empty() && t.key.len() <= MAX_ENTRIES && keys.insert(&t.key) && t.target > 0, "invalid daily template identity");
            ensure!(!t.rewards.is_empty() && t.rewards.len() <= MAX_ENTRIES, "invalid reward list");
            for reward in &t.rewards {
                match reward {
                    Reward::Isk { amount } => ensure!(!amount.is_negative() && !amount.is_zero() && amount.split_precision().is_some(), "invalid ISK reward"),
                    Reward::Evermark { amount } => ensure!(*amount > 0 && *amount <= i64::MAX as u64, "invalid LP reward"),
                    Reward::SkillPoints { amount } => ensure!(*amount > 0, "invalid skill reward"),
                    Reward::Item { type_id, amount } => ensure!(*amount > 0 && *amount <= i32::MAX as u32 && *type_id > 0 && match context { ValidationContext::Activation(sde) => sde.types.get(*type_id).is_some(), ValidationContext::Retained => true }, "invalid item reward"),
                    Reward::Plex { whole_units } => ensure!(*whole_units > 0 && whole_units.checked_mul(infinity_core::consts::PLEX_HUNDREDTHS as u64).is_some_and(|v| v <= i64::MAX as u64), "invalid PLEX reward"),
                }
            }
            if let ValidationContext::Activation(sde) = context {
                ensure!(match t.category {
                    Category::Ordinary => crate::services::daily_goals::progress::source::supports(t.method.metadata_key()),
                    Category::Bonus | Category::Month => matches!(t.method, Method::CompleteGoal { .. }),
                }, "daily source unavailable");
                let metadata = sde.contribution_methods.get(t.method.metadata_key()).context("missing contribution method")?;
                ensure!(positive_message_ref(metadata.title_id) && positive_message_ref(metadata.description_id) && sde.localization.english(metadata.title_id).is_some() && sde.localization.english(metadata.description_id).is_some() && sde.localization.chinese(metadata.title_id).is_some() && sde.localization.chinese(metadata.description_id).is_some(), "invalid or missing method localization");
            }
            validate_method(&t.method, context)?;
        }
        let ordinary: HashSet<_> = value.ordinary.iter().map(|t| t.key.as_str()).collect();
        let mut pooled = HashSet::new();
        for pool in &value.slot_pools {
            ensure!(!pool.is_empty() && pool.len() <= MAX_ENTRIES && pool.iter().all(|key| ordinary.contains(key.as_str()) && pooled.insert(key)), "invalid or overlapping slot pool");
        }
        ensure!(value.ordinary.len() >= 4, "not enough distinct daily templates");
        Ok(())
    }

fn positive_u32(id: u64) -> bool { id > 0 && u32::try_from(id).is_ok() }

fn positive_message_ref(id: i64) -> bool { u64::try_from(id).ok().is_some_and(positive_u32) }

fn validate_method(method: &Method, context: ValidationContext<'_>) -> anyhow::Result<()> {
    let bounded = |len| len > 0 && len <= MAX_ENTRIES;
    let system = |m: &Matcher| match m { Matcher::Any => true, Matcher::Id { id } => i64::try_from(*id).ok().is_some_and(|id| match context { ValidationContext::Activation(sde) => sde.map.system(id).is_some(), ValidationContext::Retained => id > 0 }), _ => false };
    let type_match = |m: &Matcher| match m { Matcher::Any => true, Matcher::Type { id } => match context { ValidationContext::Activation(sde) => sde.types.get(*id).is_some(), ValidationContext::Retained => *id > 0 }, _ => false };
    let id_match = |m: &Matcher| matches!(m, Matcher::Any | Matcher::Id { id: 1.. });
    let id_match_u32 = |m: &Matcher| match m { Matcher::Any => true, Matcher::Id { id } => positive_u32(*id), _ => false };
    let identity = |m: &Matcher| match m {
        Matcher::Any => true,
        Matcher::Character { id } | Matcher::Corporation { id } => positive_u32(*id),
        Matcher::Alliance { id } => *id > 0 && i32::try_from(*id).is_ok(),
        Matcher::Faction { id } => *id > 0,
        _ => false,
    };
    let combat = |v: &Vec<CombatEntry>| bounded(v.len()) && v.iter().all(|e| system(&e.system) && type_match(&e.ship) && identity(&e.identity));
    let valid = match method {
        Method::KillNpc { entries } | Method::SalvageWreck { entries } => bounded(entries.len()) && entries.iter().all(|e| system(&e.system)),
        Method::DamageShip { entries } | Method::RemoteRepairArmor { entries } | Method::RemoteRepairShields { entries } => combat(entries),
        Method::MineOre { entries } => bounded(entries.len()) && entries.iter().all(|e| system(&e.system) && type_match(&e.ore)),
        Method::CaptureFwComplex { entries } | Method::DefendFwComplex { entries } => bounded(entries.len()) && entries.iter().all(|e| system(&e.system) && id_match(&e.faction) && id_match_u32(&e.archetype)),
        Method::ScanSignature { entries } => bounded(entries.len()) && entries.iter().all(|e| system(&e.system) && id_match_u32(&e.signature)),
        Method::ManufactureItem { entries } => bounded(entries.len()) && entries.iter().all(|e| (match &e.facility { Matcher::Any => true, Matcher::Station { id } => i64::try_from(*id).ok().is_some_and(|id| match context { ValidationContext::Activation(sde) => sde.map.station(id).is_some(), ValidationContext::Retained => id > 0 }), Matcher::Structure { id } => *id > 0 && *id <= i64::MAX as u64, _ => false }) && type_match(&e.item)),
        Method::EarnLoyaltyPoints { entries } => bounded(entries.len()) && entries.iter().all(|e| id_match_u32(&e.corporation)),
        Method::CompleteGoal { entries } => bounded(entries.len()) && entries.iter().all(|e| (matches!(&e.goal, Matcher::Any) || matches!(&e.goal, Matcher::Goal { uuid } if infinity_content::uuid_text::parse(uuid, infinity_content::uuid_text::Case::Either).is_some())) && matches!(&e.category, Matcher::Any | Matcher::Ordinary | Matcher::Bonus | Matcher::Month)),
        Method::SpaceJump => true,
    };
    ensure!(valid, "invalid contribution matcher");
    Ok(())
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
