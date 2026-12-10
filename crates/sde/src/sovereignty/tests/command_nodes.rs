//! Server-spawned command nodes use their own static capture component.
use super::*;

#[test]
fn command_node_component_is_loaded_without_a_deployment_or_publication_gate() {
    let node = dao::ComponentRow {
        key: Some(TYPE_SOVEREIGNTY_COMMAND_NODE.to_string()),
        data: json!({"_key":TYPE_SOVEREIGNTY_COMMAND_NODE,
            "entosisCommandNode":{"captureTimeSeconds":19.5,"defensiveRegenRate":0.125}}).to_string(),
    };
    let data = parse(vec![row()]).unwrap().with_command_node(vec![node], Some(Some(GROUP_SOVEREIGNTY_COMMAND_NODE))).unwrap();
    let definition = data.command_node().unwrap();
    assert_eq!(definition.type_id, TYPE_SOVEREIGNTY_COMMAND_NODE);
    assert_eq!(definition.capture.capture_time_seconds, 19.5);
    assert_eq!(definition.capture.defensive_regen_rate, 0.125);
    assert_eq!(data.hub().capture.capture_time_seconds, 17.5);
    assert!(parse(vec![row()]).unwrap().with_command_node(vec![], Some(Some(GROUP_SOVEREIGNTY_COMMAND_NODE))).is_err());
}
