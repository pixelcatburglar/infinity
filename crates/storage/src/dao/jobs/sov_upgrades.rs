//! Bounded sovereignty site lifetime records in the shared game.jobs owner.
//! Payload identifies one immutable exploration site generation; no site inventory,
//! static content or eligibility authority is duplicated here.
use crate::{Error, Executor};
use tokio_postgres::Row;

pub const KIND: &str = "sov-upgrade.sites";
pub fn site_job_id(site: i64) -> String { format!("sov-upgrade:site:{site}") }
#[derive(Clone, Debug)]
pub struct SiteDeadline { pub site: i64, pub hub: i64, pub type_id: i32, pub epoch: i64, pub due_at: i64, pub completed: bool }
impl SiteDeadline {
    fn from_row(row: &Row) -> Self {
        Self { site:row.get("site_id"),hub:row.get("hub_id"),type_id:row.get("upgrade_type_id"),epoch:row.get("epoch"),due_at:row.get("due_at"),completed:row.get("completed") }
    }
}
const COLUMNS: &str = "(payload::jsonb->>'site')::bigint AS site_id,(payload::jsonb->>'hub')::bigint AS hub_id,(payload::jsonb->>'type_id')::integer AS upgrade_type_id,(payload::jsonb->>'epoch')::bigint AS epoch,due_at,(payload::jsonb->>'completed')::boolean AS completed";
pub async fn site(ex: &(impl Executor + ?Sized), site: i64) -> Result<Option<SiteDeadline>, Error> {
    Ok(ex.query_opt(&format!("SELECT {COLUMNS} FROM game.jobs WHERE job_id=$1 AND kind=$2"), &[&site_job_id(site),&KIND]).await?.as_ref().map(SiteDeadline::from_row))
}
pub async fn for_source(ex: &(impl Executor + ?Sized), hub: i64) -> Result<Vec<SiteDeadline>, Error> {
    Ok(ex.query(&format!("SELECT {COLUMNS} FROM game.jobs WHERE kind=$1 AND (payload::jsonb->>'hub')::bigint=$2 AND payload::jsonb->>'site' IS NOT NULL ORDER BY due_at,job_id"), &[&KIND,&hub]).await?.iter().map(SiteDeadline::from_row).collect())
}
pub async fn for_sites(ex: &(impl Executor + ?Sized), sites: &[i64]) -> Result<Vec<SiteDeadline>, Error> {
    let ids: Vec<_> = sites.iter().copied().map(site_job_id).collect();
    Ok(ex.query(&format!("SELECT {COLUMNS} FROM game.jobs WHERE job_id=ANY($1) AND kind=$2"), &[&ids,&KIND]).await?.iter().map(SiteDeadline::from_row).collect())
}
pub async fn cancel_source(ex: &(impl Executor + ?Sized), hub: i64) -> Result<(), Error> {
    ex.execute("DELETE FROM game.jobs WHERE kind=$1 AND (payload::jsonb->>'hub')::bigint=$2", &[&KIND,&hub]).await?;
    Ok(())
}
