//! Startup location-name rendering for `eveCfg.py` local-row formatters.
//! Uses native English/Chinese map labels and naming inputs, never runtime SQL.
//! Only those labels' literal tokens are supported; incomplete names are omitted.
//! World and NPC owner aliases share storage, but lookup keeps their precedence domains separate.
use super::Map;
use crate::rows::map::{LocationLabel, LocationName, LocationNaming};
use infinity_core::consts::{GROUP_ASTEROID_BELT, GROUP_MOON, GROUP_PLANET, GROUP_STARGATE, GROUP_SUN};
use std::collections::HashMap;

/// `carbon/common/script/util/format.py:IntToRoman`'s classical numeral range.
const MAX_ROMAN: i64 = 3999;
const ROMAN_DIGITS: [(i64, &str); 13] = [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")];

fn roman(mut number: i64) -> Option<String> {
    if !(1..=MAX_ROMAN).contains(&number) { return None; }
    let mut result = String::new();
    for (value, digits) in ROMAN_DIGITS {
        while number >= value { result.push_str(digits); number -= value; }
    }
    Some(result)
}

fn render(template: &str, tokens: &[(&str, Option<&str>)]) -> Option<String> {
    let mut text = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        text.push_str(&rest[..start]);
        let tail = &rest[start..];
        let end = tail.find('}')? + 1;
        let token = &tail[..end];
        text.push_str(tokens.iter().find(|(key, _)| *key == token)?.1?);
        rest = &tail[end..];
    }
    text.push_str(rest);
    if text.is_empty() || text.chars().any(|ch| matches!(ch, '{' | '}' | '<' | '>')) { return None; }
    Some(text)
}

fn raw_name<'a>(map: &'a Map, names: &'a HashMap<(i64, usize), String>, id: Option<i64>, language: usize) -> Option<&'a str> {
    let id = id?;
    names.get(&(id, language)).map(String::as_str).or_else(|| map.system(id).and_then(|system| system.name.as_deref()))
}

impl Map {
    /// Complete startup naming in one pass after the map rows have loaded.
    /// Explicit EN/ZH aliases also cover map divisions and NPC owner identities.
    pub fn with_location_names(mut self, rows: Vec<LocationNaming>, labels: Vec<LocationLabel>, agents: Vec<LocationName>) -> Self {
        let labels: HashMap<_, _> = labels.into_iter().map(|row| (row.label, row.text)).collect();
        let mut names: HashMap<(i64, usize), String> = HashMap::new();
        // Map aliases are available to the same formatter before station rendering.
        for row in agents {
            for (language, name) in row.text.into_iter().enumerate() {
                if let Some(name) = name { names.insert((row.item_id, language), name); }
            }
        }
        for row in rows.iter().filter(|row| !row.station) {
            if self.celestial(row.item_id).is_none() { continue; }
            for language in 0..2 {
                let name = row.explicit_name[language].clone().or_else(|| {
                    let label = match row.group_id? {
                        GROUP_SUN => "LocationStarFormatter", GROUP_PLANET => "LocationPlanetFormatter",
                        GROUP_MOON => "LocationMoonFormatter", GROUP_ASTEROID_BELT => "LocationAsteroidBeltFormatter",
                        GROUP_STARGATE => "LocationStargateFormatter", _ => return None,
                    };
                    let template = labels.get(label)?[language].as_deref()?;
                    let index = row.celestial_index.and_then(roman);
                    let orbit = row.orbit_index.map(|i| i.to_string());
                    render(template, &[
                        ("{[location]solarSystemID.rawName}", raw_name(&self, &names, row.system_id, language)),
                        ("{[location]destinationSystemID.rawName}", raw_name(&self, &names, row.destination_system, language)),
                        ("{romanCelestialIndex}", index.as_deref()), ("{orbitIndex}", orbit.as_deref()),
                        ("{[item]typeID.rawName}", row.type_name[language].as_deref()),
                    ])
                });
                if let Some(name) = name { names.insert((row.item_id, language), name); }
            }
        }
        for row in rows.iter().filter(|row| row.station) {
            if self.station(row.item_id).is_none() { continue; }
            let orbit = if row.celestial_index.is_none() { row.system_id } else { row.orbit_id };
            let label = if row.use_operation_name { "LocationNPCStationFormatter" } else { "LocationNPCStationFormatter_NoOpName" };
            for language in 0..2 {
                let name = labels.get(label).and_then(|text| text[language].as_deref()).and_then(|template| render(template, &[
                    ("{[location]orbitID.rawName}", raw_name(&self, &names, orbit, language)),
                    ("{[npcOrganization]corporationID.rawName}", row.corporation_name[language].as_deref()),
                    ("{operationName}", row.operation_name[language].as_deref()),
                ]));
                if let Some(name) = name { names.insert((row.item_id, language), name); }
            }
        }
        self.location_names.extend(names.into_iter().map(|((id, _), name)| (super::normalize_system_name(&name), id, crate::localization::normalize_search_name(&name))));
        self.location_names.sort_unstable();
        self.location_names.dedup();
        self
    }
}
