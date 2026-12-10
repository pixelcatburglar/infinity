//! Synthetic source fixtures exercise the startup compiler without client captures.
use super::*;
use serde_json::json;

fn row(id: i64, data: serde_json::Value) -> Row {
    Row { key: id.to_string(), data: data.to_string() }
}
fn event(id: i64, name: &str) -> Row { row(id, json!({"_key":id,"name":name})) }
fn achievement(id: i64, client: bool, enabled: bool, conditions: serde_json::Value) -> Row {
    row(id, json!({"_key":id,"achievementID":id,"isClientAchievement":client,
        "isEnabled":enabled,"simpleConditions":conditions}))
}

#[test]
fn compiles_full_conditions_and_keeps_disabled_admission_separate() {
    let definitions = compile(vec![
        achievement(1, true, true, json!({
            "0":{"statistic":1,"targetValue":3},
            "1":{"statistic":2,"targetValue":4_294_967_296_i64}})),
        achievement(2, false, true, json!({"0":{"statistic":3,"targetValue":1}})),
        achievement(3, true, false, json!({"0":{"statistic":4,"targetValue":1}})),
        achievement(4, true, true, json!({})),
    ], vec![event(1,"client_first"),event(2,"client_second"),event(3,"timesWarped"),event(4,"client_disabled")]).unwrap();
    assert_eq!(definitions.iter().count(), 4);
    let task = definitions.get(1).unwrap();
    assert!(task.client && task.enabled);
    assert_eq!(task.conditions, vec![
        Condition { event: "client_first".into(), target: 3 },
        Condition { event: "client_second".into(), target: 4_294_967_296 },
    ]);
    assert!(!definitions.get(2).unwrap().client);
    assert!(!definitions.client_event("timesWarped"));
    let rule = definitions.server_rules().next().unwrap();
    assert_eq!((&*rule.kind, &*rule.event, rule.measure), ("WarpCompleted", "timesWarped", Measure::Count));
    assert!(!definitions.get(3).unwrap().enabled);
    assert!(definitions.client_event("client_disabled"));
    assert!(definitions.get(4).unwrap().conditions.is_empty());
    assert!(!definitions.client_event("unknown"));
}

#[test]
fn refuses_unknown_statistics_and_mismatched_static_identity() {
    let unknown = achievement(1, true, true, json!({"0":{"statistic":2,"targetValue":1}}));
    assert!(compile(vec![unknown], vec![event(1,"client_first")]).is_err());
    let mut mismatched = achievement(1, true, true, json!({}));
    mismatched.key = "2".into();
    assert!(compile(vec![mismatched], vec![event(1,"client_first")]).is_err());
}

#[test]
fn compiled_fact_policy_distinguishes_capsules_slots_and_mining_measures() {
    use infinity_core::consts::{GROUP_CAPSULE, FLAG_HI_SLOT_FIRST, FLAG_FITTING_LAST};
    let names = ["shipLossCount", "podLossCount", "fitHiSlotCount", "fitProbeLauncher", "timesMined", "totalMined"];
    let definitions = compile(names.iter().enumerate().map(|(i, _)| {
        let id = i as i64 + 1;
        achievement(id, false, true, json!({"0":{"statistic":id,"targetValue":1}}))
    }).collect(), names.iter().enumerate().map(|(i, name)| event(i as i64 + 1, name)).collect()).unwrap();
    let rules: BTreeMap<_, _> = definitions.server_rules().map(|rule| (rule.event.as_str(), rule)).collect();
    assert_eq!(rules["shipLossCount"].exclude_group_ids, [GROUP_CAPSULE]);
    assert_eq!(rules["podLossCount"].group_ids, [GROUP_CAPSULE]);
    assert_eq!(rules["fitHiSlotCount"].slot_flags, (FLAG_HI_SLOT_FIRST..=FLAG_FITTING_LAST).collect::<Vec<_>>());
    assert_eq!(rules["fitProbeLauncher"].effect_ids, [i64::from(infinity_core::consts::dogma::EFFECT_PROBE_LAUNCHING)]);
    assert_eq!(rules["timesMined"].measure, Measure::Cycles);
    assert_eq!(rules["totalMined"].measure, Measure::Quantity);
}
