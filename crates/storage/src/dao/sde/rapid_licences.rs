//! Startup-only rapid-licence records for skillsvc.HandleSkillRapidLicences.
//! Reads all native rows in source order; validation belongs to infinity_sde.
use crate::{Error, Executor};

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<String>, Error> {
    Ok(ex.query("SELECT data::text AS data FROM sde_native.skillrapidlicences ORDER BY row_no", &[]).await?
        .iter().map(|row| row.get("data")).collect())
}
