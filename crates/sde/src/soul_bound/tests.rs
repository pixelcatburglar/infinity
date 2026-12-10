//! Synthetic default/override behavior for the startup unbinding catalogue.
use super::SoulBound;

#[test]
fn startup_rules_preserve_costs_and_override_only_the_selected_type() {
    let json = r#"{"defaultUnbindItem":{"typeID":1,"amount":2},"unbindSoulBoundItems":{"2":{"typeID":3,"amount":1}}}"#;
    let rules = SoulBound::from_rows(vec![json.into()], |id| (1..=3).contains(&id)).unwrap();
    let default = rules.rule(1).unwrap();
    assert_eq!((default.type_id, default.amount), (1, 2));
    let special = rules.rule(2).unwrap();
    assert_eq!((special.type_id, special.amount), (3, 1));
    assert_eq!(rules.rule(3), Some(default));
    assert!(rules.rule(0).is_none());
    assert!(SoulBound::from_rows(vec![json.into()], |id| id != 3).is_err());
}
