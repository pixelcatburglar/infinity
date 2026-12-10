//! Authored component profiles exercise the same startup parser as deployed roots.
use super::*;
use crate::{rows::{space_components::ComponentRow, types::TypeRow}, space_components::{ComponentDefinition, SpaceComponents}};
use serde_json::json;

fn types(group: i32) -> crate::types::Types {
    crate::types::Types::from_rows(vec![TypeRow {
        type_id: 1, published: Some(true), ship_class: None, group_id: Some(group),
        category_id: Some(CATEGORY_DEPLOYABLE), name: None, lower_name: None,
        mass: None, capacity: None, volume: None, radius: None, portion_size: None,
        base_price: None, market_group_id: None, race_id: None, icon_id: None, meta_level: None,
    }], vec![], vec![], vec![], vec![], vec![])
}

fn component() -> Value {
    json!({"_key":1,"decay":{"durationSeconds":2400,"enableInteractionExtensions":1},
        "activate":{"durationSeconds":30},"dogmatic":{"isPersisted":1},
        "deploy":{"deployAtRange":1250.0,"requiresFleet":0,"launchForOwnCorp":0,
            "maxSecurityLevel":0.45,"requiresAlliance":0,"minDistanceFromESS":1000000.0,
            "disallowInVoidSpace":0,"disallowInAbyssSpace":1,"disallowIfCynoBlocked":0,
            "disallowInWormholeSpace":1,"isForPlayerOwnableSpace":0,"minDistanceFromOwnGroup":10000.0,
            "disallowInTriglavianSpace":1,"flagAsSuspectWhenDeployed":1,
            "minDistanceFromControlTower":100000.0,"disallowInWarpDisruptedDungeon":1,
            "minDistanceFromStargatesAndStations":1000000.0,"maxPerSolarSystem":10}})
}

fn parse(group: i32, value: &Value) -> anyhow::Result<RemainingDefinition> {
    let types = types(group);
    let ty = SpaceComponents::component_types(&types).next().unwrap();
    match ComponentDefinition::from_rows(vec![ComponentRow { key: Some("1".into()), data: value.to_string() }], ty)? {
        ComponentDefinition::Remaining(definition) => Ok(definition),
        _ => panic!("remaining component expected"),
    }
}

#[test]
fn startup_profiles_preserve_behaviour_and_real_deployment_restrictions() {
    let mut data = component();
    data["decloakEmitter"] = json!({"interval":90,"decloakProbability":0.25});
    let row = parse(GROUP_MOBILE_OBSERVATORIES, &data).unwrap();
    assert!(row.suspect_when_deployed && row.deploy.disallow_in_wormhole
        && row.deploy.disallow_in_triglavian && row.deploy.disallow_in_warp_disrupted_dungeon);
    assert_eq!(row.max_per_system, Some(10));
    assert!(matches!(row.behaviour, Behaviour::Observatory { interval_seconds:90, decloak_probability:0.25 }));
    data["scanBlocker"] = json!({"range":12345,"blocksSelf":0,"systemWideBlock":0});
    data["deploy"]["minDistanceFromWormhole"] = json!(75000);
    let row = parse(GROUP_MOBILE_SCAN_INHIBITOR, &data).unwrap();
    assert_eq!(row.wormhole_m, 75000.0);
    assert!(matches!(row.behaviour, Behaviour::ScanBlocker { range_m:12345.0 }));
    data["microJumpDriver"] = json!({"maxShipMass":2000000,"interactionRange":7000,"spoolUpDurationMillisec":9000});
    let row = parse(GROUP_MOBILE_MICRO_JUMP_UNIT, &data).unwrap();
    assert!(matches!(row.behaviour, Behaviour::MicroJump { max_ship_mass:2000000.0, interaction_range_m:7000.0, spool_ms:9000 }));
}

#[test]
fn unsupported_retrieval_or_global_scan_semantics_are_not_silently_admitted() {
    let mut data = component();
    data["scanBlocker"] = json!({"range":12345,"blocksSelf":0,"systemWideBlock":0});
    data["scoop"] = json!({});
    assert!(parse(GROUP_MOBILE_SCAN_INHIBITOR, &data).is_err());
    data.as_object_mut().unwrap().remove("scoop");
    data["scanBlocker"]["systemWideBlock"] = json!(1);
    assert!(parse(GROUP_MOBILE_SCAN_INHIBITOR, &data).is_err());
    data["scanBlocker"]["systemWideBlock"] = json!(0);
    assert!(parse(GROUP_MOBILE_SCAN_INHIBITOR, &data).is_ok());
}
