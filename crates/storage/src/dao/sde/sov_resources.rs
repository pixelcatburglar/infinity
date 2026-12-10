//! Startup-only compatibility SDE resource fragments, in original row order.
//! Mirrors `sovereignty/resource/client/messenger.py`; runtime requests read
//! compiled Registry definitions, never these tables. No dynamic stock lives here.
use crate::Executor;

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<(Vec<String>, Vec<String>), crate::Error> {
    let planets = ex.query("SELECT data::text AS data FROM sde_compat.planetresources ORDER BY row_no", &[]).await?
        .iter().map(|row| row.get("data")).collect();
    let stars = ex.query("SELECT data::text AS data FROM sde_compat.starresources ORDER BY row_no", &[]).await?
        .iter().map(|row| row.get("data")).collect();
    Ok((planets, stars))
}
