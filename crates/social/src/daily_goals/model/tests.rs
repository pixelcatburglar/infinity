//! Stored daily-goal snapshots keep their typed fields and exact reward units.
use super::*;

#[test]
fn stored_template_roundtrip_keeps_classification_and_reward_units() {
    let json = serde_json::json!({
        "category": "month", "omega_required": true, "key": "monthly", "target": 9,
        "career": "soldier_of_fortune",
        "method": { "kind": "complete_goal", "entries": [{
            "goal": { "kind": "goal", "uuid": "00000000-0000-0000-0000-000000000001" },
            "category": { "kind": "ordinary" }, "period": "day"
        }] },
        "rewards": [
            { "kind": "isk", "amount": "1.25" },
            { "kind": "evermark", "amount": 2 },
            { "kind": "skill_points", "amount": 3 },
            { "kind": "item", "type_id": 4, "amount": 5 },
            { "kind": "plex", "whole_units": 6 }
        ]
    });
    let template: Template = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&template).unwrap(), json);
    assert_eq!(template.method.metadata_key(), "CompleteGoal");
    let mut legacy = json;
    let fields = legacy.as_object_mut().unwrap();
    fields.remove("category");
    fields.remove("omega_required");
    let legacy: Template = serde_json::from_value(legacy).unwrap();
    assert_eq!(legacy.category, Category::Ordinary);
    assert!(!legacy.omega_required);
}
