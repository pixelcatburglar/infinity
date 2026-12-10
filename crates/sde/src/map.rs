//! Immutable map and station records and native station standing restrictions.
//! Consumers include `eve/client/script/remote/michelle.py:491-532`,
//! `eve/client/script/parklife/autopilot.py:260-261,329-332`, and
//! `evestations/standingsrestriction.py`. Standing skill bonuses and map presentation
//! are outside this dataset. Callers supply startup rows in their existing order.
//!
//! `is_public_system` and `public_systems` expose public solar-system
//! membership: a static-map member inside the client's known-space or wormhole
//! ID ranges. The raw `systems` view keeps every row.
//! Normalized system, celestial, NPC station and NPC owner names are indexed at
//! startup from native English/Chinese labels and map naming inputs. Exact names
//! precede unique partial matches; punctuation and whitespace separate words.

use std::collections::HashMap;
use infinity_core::consts::{
    KNOWN_SPACE_SYSTEM_START, STANDING_SKILL_EXEMPT_FACTIONS, WORMHOLE_SYSTEM_END,
    WORMHOLE_SYSTEM_START,
};
use crate::rows::map::{Jump, StationStandingRestriction};

mod names;

pub struct SolarSystem {
    pub solar_system_id: i64,
    pub name: Option<String>,
    pub constellation_id: Option<i64>,
    pub region_id: Option<i64>,
    pub faction_id: Option<i64>,
    pub security: Option<f64>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
}
pub struct Region {
    pub region_id: i64,
    pub wormhole_class_id: Option<i64>,
    pub nebula_id: Option<i64>,
}
pub struct Constellation {
    pub constellation_id: i64,
    pub wormhole_class_id: Option<i64>,
}
pub struct Stargate {
    pub stargate_id: i64,
    pub solar_system_id: Option<i64>,
    pub dest_stargate_id: Option<i64>,
    pub dest_solar_system_id: Option<i64>,
}
pub struct Station {
    pub station_id: i64,
    pub type_id: Option<i64>,
    pub owner_id: Option<i64>,
    pub solar_system_id: Option<i64>,
    pub constellation_id: Option<i64>,
    pub region_id: Option<i64>,
    pub operation_id: Option<i64>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    pub security: Option<f64>,
}
pub struct Celestial {
    pub item_id: i64,
    pub type_id: Option<i64>,
    pub solar_system_id: Option<i64>,
    pub group_id: Option<i64>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    pub radius: Option<f64>,
    pub celestial_index: Option<i64>,
}

pub struct Map {
    systems: Vec<SolarSystem>,
    regions: Vec<Region>,
    constellations: Vec<Constellation>,
    stargates: Vec<Stargate>,
    stations: Vec<Station>,
    celestials: Vec<Celestial>,
    system_index: HashMap<i64, usize>,
    location_names: Vec<(String, i64, String)>,
    region_index: HashMap<i64, usize>,
    constellation_index: HashMap<i64, usize>,
    stargate_index: HashMap<i64, usize>,
    station_index: HashMap<i64, usize>,
    celestial_index: HashMap<i64, usize>,
    system_celestials: HashMap<i64, Vec<usize>>,
    owner_stations: HashMap<i64, Vec<usize>>,
    jumps: HashMap<i64, Vec<i64>>,
    station_standing_restrictions: HashMap<i64, HashMap<i32, f64>>,
}

/// More than one distinct destination matches a static name.
#[derive(Debug)]
pub struct SystemNameAmbiguous;

fn normalize_system_name(name: &str) -> String {
    let mut result = String::with_capacity(name.len());
    let mut separator = false;
    for ch in name.chars() {
        if ch.is_alphanumeric() {
            if separator && !result.is_empty() { result.push(' '); }
            result.extend(ch.to_lowercase());
            separator = false;
        } else {
            separator = true;
        }
    }
    result
}

/// Public-membership ID half of the public-system rule: the client's
/// known-space or wormhole solar-system ranges, both closed. A range hit
/// alone is not membership; the map methods below also require a real row.
fn is_public_system_id(id: i64) -> bool {
    (KNOWN_SPACE_SYSTEM_START..=(WORMHOLE_SYSTEM_START - 1)).contains(&id)
        || (WORMHOLE_SYSTEM_START..=WORMHOLE_SYSTEM_END).contains(&id)
}

impl Map {
    pub fn from_rows(
        systems: Vec<SolarSystem>, regions: Vec<Region>, constellations: Vec<Constellation>,
        stargates: Vec<Stargate>, stations: Vec<Station>, celestials: Vec<Celestial>,
        jumps: Vec<Jump>, restrictions: Vec<StationStandingRestriction>,
    ) -> anyhow::Result<Self> {
        let system_index = systems.iter().enumerate().map(|(i, r)| (r.solar_system_id, i)).collect();
        let mut location_names: Vec<_> = systems.iter()
            .filter_map(|row| row.name.as_ref().map(|name| (
                normalize_system_name(name), row.solar_system_id,
                crate::localization::normalize_search_name(name),
            ))).collect();
        location_names.sort_unstable();
        let region_index = regions.iter().enumerate().map(|(i, r)| (r.region_id, i)).collect();
        let constellation_index = constellations.iter().enumerate().map(|(i, r)| (r.constellation_id, i)).collect();
        let stargate_index = stargates.iter().enumerate().map(|(i, r)| (r.stargate_id, i)).collect();
        let station_index = stations.iter().enumerate().map(|(i, r)| (r.station_id, i)).collect();
        let celestial_index = celestials.iter().enumerate().map(|(i, r)| (r.item_id, i)).collect();
        let mut system_celestials: HashMap<i64, Vec<usize>> = HashMap::new();
        for (i, row) in celestials.iter().enumerate() {
            if let Some(system) = row.solar_system_id { system_celestials.entry(system).or_default().push(i); }
        }
        let mut owner_stations: HashMap<i64, Vec<usize>> = HashMap::new();
        for (i, row) in stations.iter().enumerate() {
            if let Some(owner) = row.owner_id { owner_stations.entry(owner).or_default().push(i); }
        }
        let mut adjacency: HashMap<i64, Vec<i64>> = HashMap::new();
        for row in jumps { adjacency.entry(row.from_solar_system_id).or_default().push(row.to_solar_system_id); }
        for destinations in adjacency.values_mut() { destinations.sort_unstable(); destinations.dedup(); }
        let station_standing_restrictions = project_station_standing_restrictions(restrictions)?;
        Ok(Self { systems, regions, constellations, stargates, stations, celestials, system_index, location_names, region_index, constellation_index, stargate_index, station_index, celestial_index, system_celestials, owner_stations, jumps: adjacency, station_standing_restrictions })
    }
    pub fn system(&self, id: i64) -> Option<&SolarSystem> { self.system_index.get(&id).map(|&i| &self.systems[i]) }
    /// Resolve an ID, normalized exact name, or unique partial name.
    /// `Err` denotes ambiguity; `Ok(None)` denotes no matching system.
    pub fn find_system(&self, text: &str) -> Result<Option<&SolarSystem>, SystemNameAmbiguous> {
        if let Ok(id) = text.trim().parse::<i64>() { return Ok(self.system(id)); }
        let name = normalize_system_name(text);
        Ok(self.find_name(&name, |id| self.system_index.contains_key(&id))?.and_then(|id| self.system(id)))
    }
    /// Resolve the world domain before NPC owners, preserving ambiguity within each.
    /// Exact names precede unique partial matches; same-ID aliases are one match.
    pub fn find_location(&self, text: &str) -> Result<Option<i64>, SystemNameAmbiguous> {
        let name = normalize_system_name(text);
        let is_world = |id| self.system_index.contains_key(&id)
            || self.station_index.contains_key(&id) || self.celestial_index.contains_key(&id);
        let world = self.find_name(&name, &is_world)?;
        if world.is_some() { return Ok(world); }
        self.find_name(&name, |id| !is_world(id) && !self.region_index.contains_key(&id) && !self.constellation_index.contains_key(&id))
    }
    fn find_name(&self, name: &str, accepts: impl Fn(i64) -> bool) -> Result<Option<i64>, SystemNameAmbiguous> {
        if name.is_empty() { return Ok(None); }
        let start = self.location_names.partition_point(|(candidate, _, _)| candidate.as_str() < name);
        let unique = |matches: &mut dyn Iterator<Item = i64>| {
            let Some(first) = matches.next() else { return Ok(None); };
            for id in matches { if id != first { return Err(SystemNameAmbiguous); } }
            Ok(Some(first))
        };
        let exact = unique(&mut self.location_names[start..].iter().take_while(|(candidate, _, _)| candidate.as_str() == name)
            .filter(|(_, id, _)| accepts(*id)).map(|(_, id, _)| *id))?;
        if exact.is_some() { return Ok(exact); }
        unique(&mut self.location_names.iter().filter(|(candidate, id, _)| candidate.contains(name) && accepts(*id)).map(|(_, id, _)| *id))
    }
    pub fn region(&self, id: i64) -> Option<&Region> { self.region_index.get(&id).map(|&i| &self.regions[i]) }
    pub fn constellation(&self, id: i64) -> Option<&Constellation> { self.constellation_index.get(&id).map(|&i| &self.constellations[i]) }
    pub fn stargate(&self, id: i64) -> Option<&Stargate> { self.stargate_index.get(&id).map(|&i| &self.stargates[i]) }
    pub fn station(&self, id: i64) -> Option<&Station> { self.station_index.get(&id).map(|&i| &self.stations[i]) }
    /// Required raw standing for an owner and service, or `None` if unrestricted.
    pub fn required_station_standing(&self, owner: i64, service: i32) -> Option<f64> {
        self.station_standing_restrictions.get(&owner)?.get(&service).copied()
    }
    pub fn celestial(&self, id: i64) -> Option<&Celestial> { self.celestial_index.get(&id).map(|&i| &self.celestials[i]) }
    pub fn systems(&self) -> impl Iterator<Item = &SolarSystem> { self.systems.iter() }
    /// Lowercase literal EN/ZH aliases prepared at startup, including composed station names.
    pub fn names(&self) -> impl Iterator<Item = (i64, &str)> {
        self.location_names.iter().map(|(_, id, name)| (*id, name.as_str()))
    }
    pub fn stations(&self) -> impl Iterator<Item = &Station> { self.stations.iter() }
    pub fn all_celestials(&self) -> impl Iterator<Item = &Celestial> { self.celestials.iter() }
    pub fn celestials(&self, system: i64) -> impl Iterator<Item = &Celestial> { self.system_celestials.get(&system).into_iter().flatten().map(|&i| &self.celestials[i]) }
    pub fn stations_by_owner(&self, owner: i64) -> impl Iterator<Item = &Station> { self.owner_stations.get(&owner).into_iter().flatten().map(|&i| &self.stations[i]) }
    pub fn jumps(&self, system: i64) -> &[i64] { self.jumps.get(&system).map_or(&[], Vec::as_slice) }
    /// Whether `id` names a public solar system: a map member inside the
    /// client's known-space or wormhole ID ranges.
    pub fn is_public_system(&self, id: i64) -> bool {
        is_public_system_id(id) && self.system(id).is_some()
    }
    /// Every public solar system: map members inside the client's known-space
    /// or wormhole ID ranges, including systems without stargates.
    pub fn public_systems(&self) -> impl Iterator<Item = &SolarSystem> {
        self.systems().filter(|system| is_public_system_id(system.solar_system_id))
    }
}

fn project_station_standing_restrictions(
    restrictions: Vec<StationStandingRestriction>,
) -> anyhow::Result<HashMap<i64, HashMap<i32, f64>>> {
    let mut projected = HashMap::new();
    for row in restrictions {
        let owner_text = row.owner.as_deref().ok_or_else(|| anyhow::anyhow!("station restriction has no owner"))?;
        let owner: i64 = owner_text.parse().map_err(|_| anyhow::anyhow!("invalid station restriction owner {owner_text}"))?;
        let services_text = row.services.as_deref().ok_or_else(|| anyhow::anyhow!("station restriction owner {owner} has no services"))?;
        let services: serde_json::Value = serde_json::from_str(services_text)
            .map_err(|e| anyhow::anyhow!("invalid station restriction services for owner {owner}: {e}"))?;
        let services = services.as_object().ok_or_else(|| anyhow::anyhow!("station restriction services for owner {owner} are not an object"))?;
        let mut thresholds = HashMap::new();
        for (service_text, value) in services {
            let service: i32 = service_text.parse().map_err(|_| anyhow::anyhow!("invalid station restriction service {service_text} for owner {owner}"))?;
            if !STANDING_SKILL_EXEMPT_FACTIONS.contains(&owner) {
                anyhow::bail!("station restriction owner {owner} service {service} is not exempt from standing skill bonuses");
            }
            let threshold = value.as_f64().filter(|v| v.is_finite())
                .ok_or_else(|| anyhow::anyhow!("invalid station restriction threshold for owner {owner} service {service}"))?;
            if thresholds.insert(service, threshold).is_some() {
                anyhow::bail!("duplicate station restriction for owner {owner} service {service}");
            }
        }
        if projected.insert(owner, thresholds).is_some() {
            anyhow::bail!("duplicate station restriction owner {owner}");
        }
    }
    Ok(projected)
}

#[cfg(test)] mod tests;
