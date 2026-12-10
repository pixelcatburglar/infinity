//! Durable source clocks for Hub-generated exploration sites.
//! Mirrors sovereignty upgrade availability, not a second site inventory:
//! concrete sites remain in game.exploration_sites. All statements run in the
//! caller's allocation or lifecycle transaction; no static data is queried.
use crate::{Error, Executor};
use tokio_postgres::Row;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clock {
    pub hub: i64,
    pub type_id: i32,
    pub effect_index: i64,
    pub slot: i64,
    pub epoch: i64,
    pub eligible: bool,
    pub next_spawn_at: i64,
    pub spawned_at: Option<i64>,
    pub ordinal: i64,
    pub site_id: Option<i64>,
}
const COLUMNS: &str = "hub_id,upgrade_type_id,effect_index,slot,ownership_epoch,eligible,next_spawn_at,spawned_at,ordinal,site_id";
impl Clock {
    fn from_row(row: &Row) -> Self {
        Self { hub: row.get("hub_id"), type_id: row.get("upgrade_type_id"),
            effect_index: row.get("effect_index"), slot: row.get("slot"),
            epoch: row.get("ownership_epoch"), eligible: row.get("eligible"),
            next_spawn_at: row.get("next_spawn_at"), spawned_at: row.get("spawned_at"),
            ordinal: row.get("ordinal"), site_id: row.get("site_id") }
    }
}
pub async fn list(ex: &(impl Executor + ?Sized), hub: i64) -> Result<Vec<Clock>, Error> {
    Ok(ex.query(&format!("SELECT {COLUMNS} FROM game.sov_upgrade_site_clocks WHERE hub_id=$1 ORDER BY upgrade_type_id,effect_index,slot"), &[&hub]).await?.iter().map(Clock::from_row).collect())
}
pub async fn by_site(ex: &(impl Executor + ?Sized), site: i64) -> Result<Option<Clock>, Error> {
    Ok(ex.query_opt(&format!("SELECT {COLUMNS} FROM game.sov_upgrade_site_clocks WHERE site_id=$1"), &[&site]).await?.as_ref().map(Clock::from_row))
}
/// The source system lock serializes allocation, generation and clear workers.
pub async fn source_system(ex: &(impl Executor + ?Sized), hub: i64) -> Result<Option<i64>, Error> {
    Ok(ex.query_opt("SELECT system_id FROM game.sov_systems WHERE hub_item_id=$1", &[&hub]).await?.map(|row| row.get("system_id")))
}
pub async fn insert(ex: &(impl Executor + ?Sized), clock: &Clock) -> Result<(), Error> {
    ex.execute("INSERT INTO game.sov_upgrade_site_clocks(hub_id,upgrade_type_id,effect_index,slot,ownership_epoch,eligible,next_spawn_at,spawned_at,ordinal,site_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT DO NOTHING",
        &[&clock.hub,&clock.type_id,&clock.effect_index,&clock.slot,&clock.epoch,&clock.eligible,&clock.next_spawn_at,&clock.spawned_at,&clock.ordinal,&clock.site_id]).await?;
    Ok(())
}
pub async fn save(ex: &(impl Executor + ?Sized), before: &Clock, after: &Clock) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.sov_upgrade_site_clocks SET ownership_epoch=$5,eligible=$6,next_spawn_at=$7,spawned_at=$8,ordinal=$9,site_id=$10 WHERE hub_id=$1 AND upgrade_type_id=$2 AND effect_index=$3 AND slot=$4 AND ownership_epoch=$11 AND ordinal=$12 AND site_id IS NOT DISTINCT FROM $13 AND eligible=$14",
        &[&after.hub,&after.type_id,&after.effect_index,&after.slot,&after.epoch,&after.eligible,&after.next_spawn_at,&after.spawned_at,&after.ordinal,&after.site_id,&before.epoch,&before.ordinal,&before.site_id,&before.eligible]).await? == 1)
}
/// Revocation and retirement remove the persisted scanner identity, objects and
/// resources in the same transaction as the eligibility transition.
pub async fn retire(ex: &(impl Executor + ?Sized), site: i64) -> Result<Vec<i64>, Error> {
    if let Some(row) = crate::dao::exploration::lock_site(ex, site).await? {
        for container in row.containers.iter().flatten() {
            crate::dao::exploration::delete_container(ex, *container).await?;
        }
        let resources = crate::dao::asteroids::delete_field(ex, row.system, site).await?;
        crate::dao::exploration::delete_site(ex, site).await?;
        Ok(resources)
    } else { Ok(Vec::new()) }
}
/// A cold source may have been destroyed before its publication reached an
/// actor. This checks a bounded captured ID set, never polls the database.
pub async fn existing(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<Vec<i64>, Error> {
    Ok(ex.query("SELECT site_id FROM game.exploration_sites WHERE site_id=ANY($1)", &[&ids]).await?.iter().map(|row| row.get("site_id")).collect())
}

pub async fn discard(ex: &(impl Executor + ?Sized), clock: &Clock) -> Result<(), Error> {
    ex.execute("DELETE FROM game.sov_upgrade_site_clocks WHERE hub_id=$1 AND upgrade_type_id=$2 AND effect_index=$3 AND slot=$4 AND ownership_epoch=$5",
        &[&clock.hub,&clock.type_id,&clock.effect_index,&clock.slot,&clock.epoch]).await?;
    Ok(())
}
