//! Durable per-container hacking attempts and failure response generations.
//! Mirrors hackingMgr terminal semantics; uses only game.exploration_sites.
//! Callers own transactions and physical publication. Ordinary site saves never
//! write failed_hacks, so stale scene snapshots cannot erase accepted terminals.
//! Concurrent games retain only each character's pending token and one latest
//! accepted failure receipt, not an append-only history of past attempts.
use crate::{Error, Executor};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Failure {
    pub attempts: i64,
    /// Only live game identities, one per character; consumed at terminal.
    #[serde(default)]
    pub pending: BTreeMap<i64, i64>,
    pub character: i64,
    #[serde(default)]
    pub accepted_attempt: i64,
    pub failures: i64,
    pub response_generation: i64,
    pub response_cleared: bool,
    pub destroyed: bool,
}
pub type Failures = BTreeMap<i64, Failure>;

/// Lock the owning site before changing any can's generation or inventory.
pub async fn load(ex: &(impl Executor + ?Sized), site: i64, lock: bool) -> Result<Option<Failures>, Error> {
    let sql = if lock { "SELECT failed_hacks::text AS failures FROM game.exploration_sites WHERE site_id=$1 FOR UPDATE" }
        else { "SELECT failed_hacks::text AS failures FROM game.exploration_sites WHERE site_id=$1" };
    ex.query_opt(sql, &[&site]).await?.map(from_row).transpose()
}

fn from_row(row: tokio_postgres::Row) -> Result<Failures, Error> {
    serde_json::from_str(&row.get::<_, String>("failures")).map_err(|e| Error::Progress(e.into()))
}

/// The same site row serializes successful claims and failure terminals.
pub async fn lock_unhacked(ex: &(impl Executor + ?Sized), site: i64, can: i64) -> Result<Option<Failures>, Error> {
    ex.query_opt("SELECT failed_hacks::text AS failures FROM game.exploration_sites
        WHERE site_id=$1 AND $2=ANY(containers) AND NOT ($2=ANY(hacked)) FOR UPDATE",
        &[&site,&can]).await?.map(from_row).transpose()
}

pub struct Projection {
    pub failures: Failures,
    pub hacked: Vec<i64>,
}
/// One cold/terminal read supplies both kinds of accepted container terminal.
pub async fn projection(ex: &(impl Executor + ?Sized), site: i64) -> Result<Option<Projection>, Error> {
    ex.query_opt("SELECT failed_hacks::text AS failures,hacked FROM game.exploration_sites WHERE site_id=$1",
        &[&site]).await?.map(|row| {
            let hacked = row.get("hacked");
            Ok(Projection { failures: from_row(row)?, hacked })
        }).transpose()
}
pub async fn save(ex: &(impl Executor + ?Sized), site: i64, failures: &Failures) -> Result<(), Error> {
    let json = serde_json::to_string(failures).map_err(|e| Error::Progress(e.into()))?;
    ex.execute("UPDATE game.exploration_sites SET failed_hacks=$2::text::jsonb WHERE site_id=$1", &[&site, &json]).await?;
    Ok(())
}

/// A retired cohort cannot clear a newer response or unlock a destroyed can.
pub async fn defeated(ex: &(impl Executor + ?Sized), site: i64, can: i64, generation: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.exploration_sites
        SET failed_hacks=jsonb_set(failed_hacks,ARRAY[$2::bigint::text,'response_cleared'],'true'::jsonb)
        WHERE site_id=$1 AND (failed_hacks->$2::bigint::text->>'response_generation')::bigint=$3
        AND (failed_hacks->$2::bigint::text->>'destroyed')::boolean=false
        AND (failed_hacks->$2::bigint::text->>'response_cleared')::boolean=false",
        &[&site,&can,&generation]).await? == 1)
}
