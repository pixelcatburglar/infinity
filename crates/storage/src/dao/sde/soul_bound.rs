//! Startup-only native unbinding configuration projection for soulBound/fsd.
//! Parsing and reference validation belong to infinity_sde; no game state is read.
use crate::{Error, Executor};

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<String>, Error> {
    Ok(ex.query("SELECT data::text AS data FROM sde_native.soulbounditemunbindconfig ORDER BY row_no", &[]).await?
        .iter().map(|row| row.get("data")).collect())
}
