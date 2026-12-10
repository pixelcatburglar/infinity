//! Startup rapid-licence admission for skillsvc.HandleSkillRapidLicences.
//! Native records are validated against published typed skills and prerequisite closure.
//! Runtime item ownership and skill grants are caller-owned.
use crate::db::Db;
use infinity_core::consts::CATEGORY_SKILL;
use infinity_sde::{rapid_licences::RapidLicences, skill_plans::SkillPlans, types::Types};

/// Admitted native catalogue version: all raw records, including unpublished licences.
const NATIVE_RECORDS: usize = 48;
/// Published licences in the supported native catalogue version.
const PUBLISHED_LICENCES: usize = 42;

pub(super) async fn load(db: &Db, types: &Types, plans: &SkillPlans) -> anyhow::Result<RapidLicences> {
    let rows = infinity_storage::dao::sde::rapid_licences::load(db).await?;
    anyhow::ensure!(rows.len() == NATIVE_RECORDS, "unexpected rapid-licence native catalogue size");
    let licences = RapidLicences::from_rows(rows,
        |id| types.get(id).is_some_and(|ty| ty.published == Some(true)),
        |id| types.get(id).is_some_and(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_SKILL)), plans)?;
    anyhow::ensure!(licences.len() == PUBLISHED_LICENCES, "unexpected published rapid-licence catalogue size");
    Ok(licences)
}
