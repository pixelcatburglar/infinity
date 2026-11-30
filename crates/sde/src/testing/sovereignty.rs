//! Minimal valid Hub data for shared server fixtures; parser invariants live in infinity_sde.
use infinity_core::consts::{GROUP_SOVEREIGNTY_HUB, TYPE_SOVEREIGNTY_HUB};
use crate::{rows::space_components::ComponentRow, sovereignty::Sovereignty};

pub fn empty() -> Sovereignty {
    let data = serde_json::json!({
        "_key": TYPE_SOVEREIGNTY_HUB,
        "physics": {"isAlwaysGlobal": 0},
        "deploy": {
            "defaultOwner": 1, "deployAtRange": 0, "requiresFleet": 0,
            "launchForOwnCorp": 0, "maxSecurityLevel": 0, "requiresAlliance": 0,
            "fixedStarDistance": 0, "maxPerSolarSystem": 1,
            "disallowInVoidSpace": 0, "disallowInAbyssSpace": 0, "disallowIfCynoBlocked": 0,
            "disallowInWormholeSpace": 0, "isForPlayerOwnableSpace": 0,
            "minDistanceFromOwnGroup": 0, "disallowInTriglavianSpace": 0,
            "flagAsSuspectWhenDeployed": 0, "minDistanceFromControlTower": 0,
            "disallowInWarpDisruptedDungeon": 0, "minDistanceFromStargatesAndStations": 0
        },
        "entosisSovereigntyHub": {"campaignEventType": 0, "captureTimeSeconds": 1, "defensiveRegenRate": 0}
    });
    Sovereignty::from_rows(vec![ComponentRow { key: Some(TYPE_SOVEREIGNTY_HUB.to_string()), data: data.to_string() }],
        Some(Some(GROUP_SOVEREIGNTY_HUB))).expect("valid synthetic Hub")
}
