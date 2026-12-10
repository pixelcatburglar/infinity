use super::*;

fn row(owner: i64, services: &str) -> StationStandingRestriction {
    StationStandingRestriction { owner: Some(owner.to_string()), services: Some(services.to_owned()) }
}

fn map_with(restrictions: Vec<StationStandingRestriction>) -> Map {
    Map::from_rows(Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), restrictions).unwrap()
}

#[test]
fn empty_and_missing_restrictions_are_unrestricted() {
    let map = map_with(vec![row(42, "{}")]);
    assert_eq!(map.required_station_standing(42, 7), None);
    assert_eq!(map.required_station_standing(43, 7), None);
}

#[test]
fn exempt_owner_threshold_is_available() {
    let owner = STANDING_SKILL_EXEMPT_FACTIONS[0];
    let map = map_with(vec![row(owner, r#"{"7":1.25}"#)]);
    assert_eq!(map.required_station_standing(owner, 7), Some(1.25));
    assert_eq!(map.required_station_standing(owner, 8), None);
}

#[test]
fn malformed_services_and_thresholds_are_rejected() {
    let owner = STANDING_SKILL_EXEMPT_FACTIONS[0];
    for services in ["null", "[]", r#"{"invalid":1}"#, r#"{"7":"1"}"#, r#"{"7":null}"#, r#"{"7":"NaN"}"#, r#"{"7":1e999}"#] {
        assert!(project_station_standing_restrictions(vec![row(owner, services)]).is_err(), "accepted {services}");
    }
}

#[test]
fn populated_nonexempt_owner_is_rejected_with_context() {
    let error = project_station_standing_restrictions(vec![row(42, r#"{"7":1}"#)]).unwrap_err().to_string();
    assert!(error.contains("42"), "{error}");
    assert!(error.contains("7"), "{error}");
}

#[test]
fn public_membership_requires_a_real_system_row() {
    let map = map_with(vec![]);
    for id in [KNOWN_SPACE_SYSTEM_START, WORMHOLE_SYSTEM_START - 1, WORMHOLE_SYSTEM_START, WORMHOLE_SYSTEM_END, WORMHOLE_SYSTEM_END + 1] {
        assert!(!map.is_public_system(id));
    }
    assert_eq!(map.public_systems().count(), 0);
}

#[test]
fn solar_names_resolve_ids_exact_and_unique_partial_but_refuse_ambiguity() {
    let systems = [(1, "Alpha-Centauri"), (2, "Alpha Prime"), (3, "Prime")].into_iter()
        .map(|(solar_system_id, name)| SolarSystem {
            solar_system_id, name: Some(name.into()), constellation_id: None,
            region_id: None, faction_id: None, security: None, x: None, y: None, z: None,
        }).collect();
    let map = Map::from_rows(systems, vec![], vec![], vec![], vec![], vec![], vec![], vec![]).unwrap();
    for text in ["1", " ALPHA--Centauri ", "centauri"] {
        assert_eq!(map.find_system(text).unwrap().unwrap().solar_system_id, 1);
    }
    assert_eq!(map.find_system("prime").unwrap().unwrap().solar_system_id, 3, "exact precedes partial");
    assert!(map.find_system("alpha").is_err());
    assert!(map.find_system("unknown").unwrap().is_none());
    assert!(map.find_system("999").unwrap().is_none());
    assert!(map.find_system("---").unwrap().is_none());
}

#[test]
fn location_names_render_map_tokens_deduplicate_aliases_and_refuse_distinct_ids() {
    use crate::rows::map::{LocationLabel, LocationName, LocationNaming};
    use infinity_core::consts::{GROUP_MOON, GROUP_PLANET, GROUP_STARGATE};
    let systems = [(1, "Alpha"), (2, "Beta")].into_iter().map(|(solar_system_id, name)| SolarSystem {
        solar_system_id, name: Some(name.into()), constellation_id: None, region_id: None,
        faction_id: None, security: None, x: None, y: None, z: None,
    }).collect();
    let celestial = |item_id, group_id| Celestial { item_id, group_id: Some(group_id), type_id: None, solar_system_id: Some(1),
        x: None, y: None, z: None, radius: None, celestial_index: Some(4) };
    let station = Station { station_id: 20, type_id: None, owner_id: None, solar_system_id: Some(1),
        constellation_id: None, region_id: None, operation_id: None, x: None, y: None, z: None, security: None };
    let map = Map::from_rows(systems, vec![], vec![], vec![], vec![station],
        vec![celestial(10, i64::from(GROUP_PLANET)), celestial(11, i64::from(GROUP_MOON)), celestial(12, i64::from(GROUP_STARGATE)), celestial(13, i64::from(GROUP_MOON))],
        vec![], vec![]).unwrap();
    let input = |item_id, group_id| LocationNaming { item_id, system_id: Some(1), group_id, celestial_index: Some(4),
        orbit_index: Some(2), orbit_id: Some(11), station: item_id == 20, use_operation_name: true, destination_system: Some(2),
        explicit_name: [None, None], type_name: [None, None], corporation_name: [Some("Owner".into()), Some("\u{6240}\u{6709}\u{8005}".into())],
        operation_name: [Some("Office".into()), Some("\u{529e}\u{516c}\u{5ba4}".into())] };
    let mut missing = input(13, Some(GROUP_MOON));
    missing.orbit_index = None;
    let labels = [
        ("LocationPlanetFormatter", "{[location]solarSystemID.rawName}/{romanCelestialIndex}"),
        ("LocationMoonFormatter", "{[location]solarSystemID.rawName}/{romanCelestialIndex}/{orbitIndex}"),
        ("LocationStargateFormatter", "{[location]destinationSystemID.rawName}"),
        ("LocationNPCStationFormatter", "{[location]orbitID.rawName}/{[npcOrganization]corporationID.rawName}/{operationName}"),
    ].into_iter().map(|(label, text)| LocationLabel { label: label.into(), text: [Some(text.into()), Some(text.into())] }).collect();
    let map = map.with_location_names(vec![input(10, Some(GROUP_PLANET)), input(11, Some(GROUP_MOON)), input(12, Some(GROUP_STARGATE)), missing, input(20, None)],
        labels, vec![
            LocationName { item_id: 30, text: [Some("Agent".into()), Some("Other Agent".into())] },
            LocationName { item_id: 31, text: [Some("Alpha IV".into()), None] },
            LocationName { item_id: 32, text: [Some("Beta".into()), None] },
            LocationName { item_id: 33, text: [Some("Owner Office".into()), None] },
            LocationName { item_id: 34, text: [Some("Agent".into()), None] },
            LocationName { item_id: 35, text: [Some("Literal%_".into()), None] },
        ]);
    assert_eq!(map.find_location("Alpha IV").unwrap(), Some(10), "a world name wins over a homonymous agent");
    assert_eq!(map.find_location("Alpha IV 2").unwrap(), Some(11), "two language aliases are one destination");
    assert_eq!(map.find_location("Alpha IV 2 Owner Office").unwrap(), Some(20));
    assert_eq!(map.find_location("Alpha IV 2 \u{6240}\u{6709}\u{8005} \u{529e}\u{516c}\u{5ba4}").unwrap(), Some(20));
    assert!(map.names().any(|(id, name)| id == 20 && name == "alpha/iv/2/owner/office"));
    assert!(map.names().any(|(id, name)| id == 20 && name == "alpha/iv/2/\u{6240}\u{6709}\u{8005}/\u{529e}\u{516c}\u{5ba4}"));
    assert!(map.find_location("Beta").is_err(), "gate/system ambiguity must not fall through to a homonymous agent");
    assert_eq!(map.find_system("Beta").unwrap().unwrap().solar_system_id, 2);
    assert_eq!(map.find_location("Other Agent").unwrap(), Some(30));
    assert_eq!(map.find_location("Owner Office").unwrap(), Some(20), "a unique world partial match precedes an exact agent name");
    assert!(map.find_location("Agent").is_err(), "different agent IDs remain ambiguous in the fallback domain");
    assert!(map.names().any(|(id, name)| id == 35 && name == "literal%_"));
    assert_eq!(map.find_location("Literal").unwrap(), Some(35), "navigation retains punctuation normalization");
    assert!(!map.location_names.iter().any(|(_, id, _)| *id == 13), "missing required metadata never produces a partial name");
}
