//! Startup projection of typed faction data.
//! This server-startup DAO has no direct client mirror.
//! Source: `sde.chr_factions`, including the home solar-system projection.
//! Other faction fields and dynamic state are unsupported.

use crate::Executor;
use crate::Error;
use infinity_sde::factions::Faction;

fn from_row(row: &tokio_postgres::Row) -> Faction {
    Faction { faction_id: row.get("faction_id"), name: row.get("name"), lower_name: row.get("lower_name"), corporation_id: row.get("corporation_id"), solar_system_id: row.get("solar_system_id") }
}

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<Faction>, Error> {
    Ok(ex.query("SELECT faction_id::bigint AS faction_id, name, lower(name) AS lower_name, corporation_id::bigint AS corporation_id, solar_system_id::bigint AS solar_system_id FROM sde.chr_factions ORDER BY faction_id", &[]).await?.iter().map(from_row).collect())
}
