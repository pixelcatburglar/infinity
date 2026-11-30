//! Ship location, station relocation and home station persistence from
//! game.characters. Ship services retain client behavior, transactions and
//! notifications.
use crate::Executor;
use tokio_postgres::Row;
struct HomeStation { station_id: Option<i64> }
impl HomeStation { fn from_row(r: &Row) -> Self { Self { station_id: r.get("station_id") } } }
pub struct Location { pub corporation: i64, pub alliance: Option<i64>, pub station: Option<i64>, pub system: Option<i64>, pub ship: Option<i64> }
impl Location {
    fn from_row(row: &Row) -> Self { Self { corporation: row.get("corporation_id"), alliance: row.get("alliance_id"), station: row.get("station_id"), system: row.get("solar_system_id"), ship: row.get("ship_id") } }
}
pub async fn current(ex: &(impl Executor + ?Sized), me: i64) -> Result<Option<Location>, crate::Error> {
    Ok(ex.query_opt("SELECT ch.corporation_id,ch.station_id,ch.solar_system_id,ch.ship_id,(SELECT alliance_id FROM game.corporations co WHERE co.corporation_id=ch.corporation_id AND NOT co.deleted) AS alliance_id FROM game.characters ch WHERE ch.character_id=$1 AND NOT ch.deleted", &[&me]).await?.as_ref().map(Location::from_row))
}
/// Lock the character's location row FOR UPDATE, matching the exact source
/// tuple; `user` additionally binds the account when present.
pub async fn lock_location(ex:&(impl Executor+?Sized), character:i64, user:Option<i64>, ship:i64, station:Option<i64>, system:i64)->Result<bool,crate::Error> { Ok(ex.query_opt("SELECT character_id FROM game.characters WHERE character_id = $1 AND ($2::bigint IS NULL OR user_id = $2) AND ship_id = $3 AND NOT deleted AND station_id IS NOT DISTINCT FROM $4 AND solar_system_id = $5 FOR UPDATE", &[&character,&user,&ship,&station,&system]).await?.is_some()) }
/// Write the four location columns while re-validating the active ship and
/// source tuple under the lock; false means the row no longer matches.
pub async fn relocate(ex:&(impl Executor+?Sized), character:i64, ship:i64, source_station:Option<i64>, source_system:i64, station:Option<i64>, system:i64, constellation:i64, region:i64)->Result<bool,crate::Error> { Ok(ex.execute("UPDATE game.characters SET station_id = $5, solar_system_id = $6, constellation_id = $7, region_id = $8 WHERE character_id = $1 AND ship_id = $2 AND NOT deleted AND station_id IS NOT DISTINCT FROM $3 AND solar_system_id = $4", &[&character,&ship,&source_station,&source_system,&station,&system,&constellation,&region]).await? == 1) }
pub async fn location(ex:&(impl Executor+?Sized), me:i64, system:i64, constellation:i64, region:i64)->Result<u64,crate::Error> { ex.execute("UPDATE game.characters SET solar_system_id = $2, constellation_id = $3, region_id = $4 WHERE character_id = $1", &[&me,&system,&constellation,&region]).await }
pub async fn home_station(ex:&(impl Executor+?Sized), me:i64)->Result<Option<i64>,crate::Error> { Ok(HomeStation::from_row(&ex.query_one("SELECT COALESCE(home_station_id, station_id) AS station_id FROM game.characters WHERE character_id = $1", &[&me]).await?).station_id) }
/// Write the five location columns while re-validating the character, its
/// active ship, the previous station and the expected system under the
/// character lock; false means the row no longer matches. `station` is `None`
/// only for a tactical recloner arrival into space beside its carrier.
pub async fn set_medical_destination(ex:&(impl Executor+?Sized), me:i64, expected_ship:i64, expected_station:Option<i64>, expected_system:i64, capsule:i64, station:Option<i64>, system:i64, constellation:i64, region:i64)->Result<bool,crate::Error> { Ok(ex.execute("UPDATE game.characters SET ship_id = $4, station_id = $5, solar_system_id = $6, constellation_id = $7, region_id = $8 WHERE character_id = $1 AND ship_id = $2 AND NOT deleted AND station_id IS NOT DISTINCT FROM $9 AND solar_system_id = $3", &[&me,&expected_ship,&expected_system,&capsule,&station,&system,&constellation,&region,&expected_station]).await? == 1) }
