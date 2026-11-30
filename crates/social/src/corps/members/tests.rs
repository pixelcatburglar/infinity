//! Private member query grammar regressions.
use super as members;
use marshal::Value;
#[test]
fn query_grammar_checks_join_property_operator_and_types() {
    let valid = Value::list([
        Value::list([Value::str("rolesAtHQ"), Value::Int(7), Value::Int(1_i64 << 55)]),
        Value::list([Value::Int(2), Value::str("characterID"), Value::Int(11), Value::unicode("Pilot_%")]),
        Value::list([Value::Int(1), Value::str("baseID"), Value::Int(6), Value::Int(600001)]),
    ]);
    let clauses = members::parse(Some(&valid)).unwrap();
    assert_eq!(clauses.len(), 3);
    assert_eq!(clauses[1].join, 2);
    assert_eq!(clauses[2].join, 1);
    let invalid = Value::list([Value::list([Value::str("roles"), Value::Int(1), Value::Int(1)])]);
    assert!(members::parse(Some(&invalid)).is_err());
    let invalid_join = Value::list([Value::list([Value::str("baseID"), Value::Int(1), Value::Int(1)]), Value::list([Value::Int(7), Value::str("baseID"), Value::Int(1), Value::Int(2)])]);
    assert!(members::parse(Some(&invalid_join)).is_err());
    let invalid_type = Value::list([Value::list([Value::str("characterID"), Value::Int(9), Value::Int(123)])]);
    assert!(members::parse(Some(&invalid_type)).is_err());
}
