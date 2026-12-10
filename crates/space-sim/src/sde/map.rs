//! Concurrent startup loading of map, station and native standing rows.
//! Client mirrors and static validation live in `infinity_sde::map`.
//! This adapter performs no runtime map queries or presentation.

use {infinity_storage::dao::sde::map as dao, crate::db::Db};
use infinity_sde::map::Map;

pub(super) async fn load(db: &Db) -> anyhow::Result<Map> {
    let (systems, regions, constellations, stargates, stations, celestials, jumps, restrictions, names, labels, mut agents, aliases) = tokio::try_join!(
        dao::systems(db), dao::regions(db), dao::constellations(db), dao::stargates(db),
        dao::stations(db), dao::celestials(db), dao::jumps(db), dao::station_standing_restrictions(db),
        dao::names::rows(db), dao::names::labels(db), dao::names::agents(db),
        infinity_storage::dao::sde::localization::map_names(db),
    )?;
    agents.extend(aliases);
    Ok(Map::from_rows(systems, regions, constellations, stargates, stations, celestials, jumps, restrictions)?
        .with_location_names(names, labels, agents))
}

#[cfg(all(test, feature = "tests-sde"))] mod tests;
