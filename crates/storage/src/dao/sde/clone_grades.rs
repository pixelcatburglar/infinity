//! Startup-only Alpha clone families for clonegrade/storage.py.
//! Reads all native rows once; subscription state and game data are not queried.
use crate::{Error, Executor};

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<String>, Error> {
    Ok(ex.query("SELECT data::text AS data FROM sde_native.clonegrades ORDER BY row_no", &[]).await?
        .iter().map(|row| row.get("data")).collect())
}
