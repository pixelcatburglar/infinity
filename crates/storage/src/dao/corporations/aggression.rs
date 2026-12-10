//! Persisted corporation friendly-fire schedules.
//! Mirrors corporation aggression settings; reads game corporation/member rows only.
//! Transaction, authorization and notifications belong to services.
use crate::{Executor, Error};
pub mod headquarters;

/// One persisted rule, also carried by resident combat records so expiry requires no query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub pending: Option<bool>,
    pub change_after: Option<i64>,
}
impl Settings {
    pub fn effective(self, now: i64) -> bool {
        if self.change_after.is_some_and(|deadline| deadline < now) { self.pending.unwrap_or(self.enabled) } else { self.enabled }
    }
    pub fn has_pending(self, now: i64) -> bool { self.change_after.is_some_and(|deadline| deadline >= now) }
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { enabled: row.get("friendly_fire"), pending: row.get("friendly_fire_pending"), change_after: row.get("friendly_fire_change_after") }
    }
}
/// DAO-only SQL composition: aliases and placeholders are authored by callers, never wire inputs.
pub fn effective_sql(alias: &str, now_parameter: &str) -> String {
    format!("CASE WHEN {alias}.friendly_fire_change_after < {now_parameter} THEN {alias}.friendly_fire_pending ELSE {alias}.friendly_fire END")
}
pub async fn for_corps(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<Vec<(i64, Settings)>, Error> {
    Ok(ex.query("SELECT corporation_id,friendly_fire,friendly_fire_pending,friendly_fire_change_after FROM game.corporations WHERE corporation_id=ANY($1) ORDER BY corporation_id", &[&ids]).await?.iter().map(|row| (row.get("corporation_id"), Settings::from_row(row))).collect())
}
pub async fn get(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Option<Settings>, Error> {
    Ok(ex.query_opt("SELECT friendly_fire,friendly_fire_pending,friendly_fire_change_after FROM game.corporations WHERE corporation_id=$1", &[&corp]).await?.as_ref().map(Settings::from_row))
}
/// The caller holds the canonical corporation/member admission locks.
pub async fn save(ex: &(impl Executor + ?Sized), corp: i64, old: Settings, new: Settings) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.corporations SET friendly_fire=$2,friendly_fire_pending=$3,friendly_fire_change_after=$4 WHERE corporation_id=$1 AND NOT deleted AND friendly_fire=$5 AND friendly_fire_pending IS NOT DISTINCT FROM $6 AND friendly_fire_change_after IS NOT DISTINCT FROM $7", &[&corp,&new.enabled,&new.pending,&new.change_after,&old.enabled,&old.pending,&old.change_after]).await? == 1)
}
