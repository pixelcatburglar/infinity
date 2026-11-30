//! Native certified skill plan and career-path rows loaded once at startup from
//! `sde_native.skillplans` and `sde_native.careerpaths`.
//! The projection is used for certified tracking and corporation plan categories;
//! ownership and wire responses are elsewhere.
//! This module does not issue runtime static-data queries.
use crate::Executor;

use infinity_sde::rows::skill_plans::SkillPlanRow;
pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<SkillPlanRow>, crate::Error> {
    let rows = ex.query("SELECT key, data::text AS data FROM sde_native.skillplans ORDER BY row_no", &[]).await?;
    Ok(rows.iter().map(|row| SkillPlanRow { key: row.get("key"), data: row.get("data") }).collect())
}

pub async fn requirements(ex: &(impl Executor + ?Sized)) -> Result<Vec<SkillPlanRow>, crate::Error> {
    let rows = ex.query("SELECT key, data::text AS data FROM sde_native.requiredskillsfortypes ORDER BY row_no", &[]).await?;
    Ok(rows.iter().map(|row| SkillPlanRow { key: row.get("key"), data: row.get("data") }).collect())
}

/// Career-path rows feed the corporation plan category identifiers.
pub async fn careerpaths(ex: &(impl Executor + ?Sized)) -> Result<Vec<SkillPlanRow>, crate::Error> {
    let rows = ex.query("SELECT key, data::text AS data FROM sde_native.careerpaths ORDER BY row_no", &[]).await?;
    Ok(rows.iter().map(|row| SkillPlanRow { key: row.get("key"), data: row.get("data") }).collect())
}
