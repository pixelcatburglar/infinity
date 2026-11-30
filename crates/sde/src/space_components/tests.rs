//! Typed Mobile Homes component parsing and its fail-closed deployment gates.
use super::*;
use serde_json::json;

fn component() -> Value {
    json!({
        "_key": 1,
        "decay": { "durationSeconds": 2592000, "enableInteractionExtensions": 1 },
        "scoop": {},
        "deploy": {
            "deployAtRange": 250.0, "requiresFleet": 0, "launchForOwnCorp": 0,
            "maxSecurityLevel": 1.0, "requiresAlliance": 0,
            "minDistanceFromESS": 1000000.0, "disallowInVoidSpace": 0,
            "disallowInAbyssSpace": 1, "disallowIfCynoBlocked": 0,
            "disallowInWormholeSpace": 0, "isForPlayerOwnableSpace": 0,
            "minDistanceFromOwnGroup": 6000.0, "disallowInTriglavianSpace": 0,
            "flagAsSuspectWhenDeployed": 0, "minDistanceFromMoonBeacon": 75000.0,
            "minDistanceFromControlTower": 40000.0,
            "disallowInWarpDisruptedDungeon": 0,
            "minDistanceFromStargatesAndStations": 50000.0,
        },
        "fitting": { "range": 3000 },
        "activate": { "durationSeconds": 60 },
        "cargoBay": {
            "autoStack": 0, "accessRange": 2500, "allowUserAdd": 1, "allowUserTake": 1,
            "allowFreeForAll": 0, "applyLootRights": 0, "destroyAllDeposits": 0,
            "lootDropPercentage": 50, "dropNonDestroyedItems": 1,
        },
        "dogmatic": { "isPersisted": 1 },
        "reinforce": { "durationSeconds": 172800 },
    })
}

#[test]
fn depot_definition_reads_one_typed_profile() {
    let definition = depot_definition(1, Some(CATEGORY_DEPLOYABLE), Some(3000.0), &component()).expect("component definition");
    assert_eq!(
        (definition.deploy_range_m, definition.own_group_m, definition.stargates_stations_m,
            definition.control_tower_m, definition.ess_m, definition.moon_beacon_m, definition.max_security),
        (250.0, 6000.0, 50000.0, 40000.0, 1000000.0, 75000.0, 1.0));
    assert_eq!(
        (definition.activate_seconds, definition.reinforce_seconds, definition.decay_seconds,
            definition.access_range_m, definition.loot_drop_percent, definition.fitting_range_m,
            definition.cargo_capacity_m3),
        (60, 172800, 2592000, 2500.0, 50, 3000.0, 3000.0));
    let mut tractor = component();
    tractor["cargoBay"]["allowUserAdd"] = json!(0);
    tractor.as_object_mut().unwrap().remove("fitting");
    tractor.as_object_mut().unwrap().remove("reinforce");
    tractor["deploy"].as_object_mut().unwrap().remove("minDistanceFromMoonBeacon");
    let tractor = deployment_definition(1, Some(CATEGORY_DEPLOYABLE), Some(27000.0), &tractor, false).unwrap();
    assert_eq!((tractor.reinforce_seconds, tractor.fitting_range_m, tractor.moon_beacon_m), (0, 0.0, 0.0));
    assert_eq!(tractor.cargo_capacity_m3, 27000.0);
}

#[test]
fn depot_definition_refuses_gate_without_a_producer() {
    for key in ["requiresFleet", "launchForOwnCorp", "requiresAlliance", "disallowIfCynoBlocked",
        "disallowInWarpDisruptedDungeon", "flagAsSuspectWhenDeployed", "isForPlayerOwnableSpace",
        "disallowInVoidSpace", "disallowInWormholeSpace", "disallowInTriglavianSpace"] {
        let mut data = component();
        data["deploy"][key] = json!(1);
        assert!(depot_definition(1, Some(CATEGORY_DEPLOYABLE), Some(3000.0), &data).is_err(), "gate {key} must fail closed");
    }
    assert!(depot_definition(1, Some(CATEGORY_DEPLOYABLE), Some(3000.0), &component()).is_ok());
    let mut data = component();
    data["deploy"]["disallowInAbyssSpace"] = json!(0);
    assert!(depot_definition(1, Some(CATEGORY_DEPLOYABLE), Some(3000.0), &data).is_ok());
}

#[test]
fn depot_definition_requires_shared_component_and_deployable_category() {
    for key in ["decay", "scoop", "deploy", "activate", "reinforce", "cargoBay", "fitting", "dogmatic"] {
        let mut data = component();
        data.as_object_mut().unwrap().remove(key);
        assert!(depot_definition(1, Some(CATEGORY_DEPLOYABLE), Some(3000.0), &data).is_err(), "missing {key}");
    }
    assert!(depot_definition(1, None, Some(3000.0), &component()).is_err());
    assert!(depot_definition(1, Some(CATEGORY_DEPLOYABLE), None, &component()).is_err());
}

fn beacon_types(type_id: i32, published: bool) -> crate::types::Types {
    let row = crate::rows::types::TypeRow {
        type_id, published: Some(published),
        group_id: Some(if type_id == cyno::TYPE_MOBILE_CYNOSURAL_INHIBITOR {
            cyno::GROUP_MOBILE_CYNOSURAL_INHIBITOR
        } else { cyno::GROUP_MOBILE_CYNOSURAL_BEACON }),
        category_id: Some(CATEGORY_DEPLOYABLE),
        name: None, lower_name: None, mass: None, capacity: None,
        volume: None, radius: None, portion_size: None, base_price: None,
        market_group_id: None, race_id: None, icon_id: None,
    };
    crate::types::Types::from_rows(vec![row], vec![], vec![], vec![], vec![], vec![])
}

fn beacon_component(type_id: i32) -> Value {
    let covert = type_id == cyno::TYPE_COVERT_MOBILE_CYNOSURAL_BEACON;
    let mut data = json!({
        "_key": type_id,
        "decay": { "durationSeconds": if covert { 1800 } else { 3600 }, "enableInteractionExtensions": 1 },
        "deploy": {
            "deployAtRange": 1250.0, "requiresFleet": 1, "launchForOwnCorp": 0,
            "maxSecurityLevel": 0.45, "requiresAlliance": 0, "disallowInVoidSpace": 0,
            "disallowInAbyssSpace": 1, "disallowIfCynoBlocked": i64::from(!covert),
            "disallowInWormholeSpace": 1, "isForPlayerOwnableSpace": 0,
            "minDistanceFromOwnGroup": 10000.0, "disallowInTriglavianSpace": 1,
            "flagAsSuspectWhenDeployed": 0, "minDistanceFromControlTower": 50000.0,
            "disallowInWarpDisruptedDungeon": i64::from(covert)
        },
        "activate": { "durationSeconds": if covert { 60 } else { 120 } },
        "dogmatic": { "isPersisted": 1 },
        "cynoBeaconGenerator": {}
    });
    if covert { data["deploy"]["minDistanceFromESS"] = json!(1000000.0); }
    data
}

fn parse_beacon(ty: &crate::types::TypeData, data: &Value) -> anyhow::Result<ComponentDefinition> {
    ComponentDefinition::from_rows(vec![ComponentRow {
        key: Some(ty.type_id.to_string()), data: serde_json::to_string(data).unwrap(),
    }], ty)
}

#[test]
fn mobile_beacon_components_preserve_published_standard_and_covert_profiles() {
    let mut components = SpaceComponents::default();
    for (type_id, activation, decay, ess, blocked, dungeon) in [
        (cyno::TYPE_MOBILE_CYNOSURAL_BEACON, 120, 3600, 0.0, true, false),
        (cyno::TYPE_COVERT_MOBILE_CYNOSURAL_BEACON, 60, 1800, 1000000.0, false, true),
    ] {
        let types = beacon_types(type_id, true);
        let ty = SpaceComponents::component_types(&types).next().unwrap();
        components.insert_definition(type_id, parse_beacon(ty, &beacon_component(type_id)).unwrap());
        let row = components.cyno(type_id).unwrap();
        assert_eq!((row.deploy_range_m, row.own_group_m, row.control_tower_m, row.ess_m, row.max_security),
            (1250.0, 10000.0, 50000.0, ess, 0.45));
        assert_eq!((row.activate_seconds, row.decay_seconds), (activation, decay));
        assert_eq!((row.disallow_if_cyno_blocked, row.disallow_in_warp_disrupted_dungeon), (blocked, dungeon));
        assert!(row.requires_fleet && row.disallow_in_abyss && row.disallow_in_wormhole && row.disallow_in_triglavian);
    }
}

#[test]
fn mobile_beacon_components_reject_unpublished_retrievable_and_invalid_profiles() {
    let type_id = cyno::TYPE_MOBILE_CYNOSURAL_BEACON;
    let data = beacon_component(type_id);
    let unpublished = beacon_types(type_id, false);
    assert!(SpaceComponents::component_types(&unpublished).next().is_none());
    assert!(parse_beacon(unpublished.get(type_id).unwrap(), &data).is_err());
    // An unpublished high-security prototype is not admitted by group or name.
    let prototype = 58906;
    let types = beacon_types(prototype, false);
    assert!(SpaceComponents::component_types(&types).next().is_none());
    assert!(parse_beacon(types.get(prototype).unwrap(), &beacon_component(prototype)).is_err());
    let types = beacon_types(type_id, true);
    let ty = types.get(type_id).unwrap();
    let mut retrievable = data.clone();
    retrievable["scoop"] = json!({});
    assert!(parse_beacon(ty, &retrievable).is_err());
    let mut invalid = data.clone();
    invalid["deploy"]["deployAtRange"] = json!(-1.0);
    assert!(parse_beacon(ty, &invalid).is_err());
    invalid = data.clone();
    invalid["deploy"]["requiresFleet"] = json!(2);
    assert!(parse_beacon(ty, &invalid).is_err());
    invalid = data;
    invalid["decay"]["durationSeconds"] = json!(0);
    assert!(parse_beacon(ty, &invalid).is_err());
}

#[test]
fn mobile_inhibitor_components_preserve_local_range_and_distinct_admission() {
    let type_id = cyno::TYPE_MOBILE_CYNOSURAL_INHIBITOR;
    let types = beacon_types(type_id, true);
    let mut data = beacon_component(type_id);
    data.as_object_mut().unwrap().remove("cynoBeaconGenerator");
    data["cynoInhibitor"] = json!({ "range": 100000.0 });
    data["activate"]["durationSeconds"] = json!(60);
    for key in ["requiresFleet", "disallowInWormholeSpace", "disallowInTriglavianSpace", "disallowInAbyssSpace", "disallowIfCynoBlocked"] {
        data["deploy"][key] = json!(0);
    }
    data["deploy"]["minDistanceFromOwnGroup"] = json!(200000.0);
    data["deploy"]["minDistanceFromControlTower"] = json!(40000.0);
    data["deploy"]["minDistanceFromStargatesAndStations"] = json!(75000.0);
    data["deploy"]["minDistanceFromESS"] = json!(1000000.0);
    let ty = SpaceComponents::component_types(&types).next().unwrap();
    let mut components = SpaceComponents::default();
    components.insert_definition(type_id, parse_beacon(ty, &data).unwrap());
    let row = components.cyno(type_id).unwrap();
    assert_eq!((row.deploy_range_m, row.inhibition_range_m), (1250.0, Some(100000.0)));
    assert_eq!((row.activate_seconds, row.decay_seconds), (60, 3600));
    assert_eq!((row.stargate_m, row.station_m, row.ess_m), (75000.0, 75000.0, 1000000.0));
    assert!(!row.requires_fleet && !row.disallow_in_wormhole && !row.disallow_in_triglavian
        && !row.disallow_in_abyss && !row.disallow_if_cyno_blocked);
}
