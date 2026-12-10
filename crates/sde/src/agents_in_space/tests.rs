//! Space-agent navigation metadata retains identity, scene keys and stable iteration.
use super::*;
use crate::map::SolarSystem;
use crate::rows::types::{AttributeRow, TypeRow};

fn fixture() -> (Types, Map) {
    let rows = [1, 2].into_iter().map(|type_id| TypeRow {
        type_id, group_id: None, category_id: None, ship_class: None,
        name: None, lower_name: None, mass: None, capacity: None, volume: None,
        radius: None, portion_size: None, base_price: None, published: None,
        market_group_id: None, race_id: None, icon_id: None, meta_level: None,
    }).collect();
    let types = Types::from_rows(rows, vec![], vec![], vec![AttributeRow {
        type_id: 1, attribute_id: ATTR_AGENT_ID, value: 10.0,
    }], vec![], vec![]);
    let map = Map::from_rows(vec![SolarSystem {
        solar_system_id: 1, name: None, constellation_id: None, region_id: None,
        faction_id: None, security: None, x: None, y: None, z: None,
    }], vec![], vec![], vec![], vec![], vec![], vec![], vec![]).unwrap();
    (types, map)
}

fn agent(agent_id: i64, type_id: i32) -> AgentInSpace {
    AgentInSpace { agent_id, solar_system_id: 1, type_id, dungeon_id: Some(1), spawn_point_id: None }
}

#[test]
fn navigation_indexes_preserve_optional_scene_keys_and_agent_order() {
    let (types, map) = fixture();
    let data = AgentsInSpace::from_rows(vec![agent(20, 2), agent(10, 1)], &types, &map).unwrap();
    let first = data.get(10).unwrap();
    assert_eq!(first.type_id, 1);
    assert_eq!(first.dungeon_id, Some(1));
    assert_eq!(first.spawn_point_id, None);
    assert_eq!(data.in_system(1).map(|agent| agent.agent_id).collect::<Vec<_>>(), vec![10, 20]);
    assert_eq!(data.in_system(2).count(), 0);
    assert!(data.get(30).is_none());
}

#[test]
fn navigation_rejects_unknown_references_and_wrong_conversation_identity() {
    let (types, map) = fixture();
    assert!(AgentsInSpace::from_rows(vec![agent(20, 1)], &types, &map).is_err());
    assert!(AgentsInSpace::from_rows(vec![agent(10, 3)], &types, &map).is_err());
    let mut unknown_system = agent(10, 1);
    unknown_system.solar_system_id = 2;
    assert!(AgentsInSpace::from_rows(vec![unknown_system], &types, &map).is_err());
    assert!(AgentsInSpace::from_rows(vec![agent(10, 1), agent(10, 1)], &types, &map).is_err());
}
