//! Pure skill business assertions without server runtime fixtures.
use super::*;
fn assert_error(result: Result<(BTreeMap<i32, f64>, f64), CallError>, expected: &str, args: Vec<(String, Value)>) {
    match result {
        Err(CallError::User { msg, dict }) => { assert_eq!(msg, expected); assert_eq!(dict, args); }
        _ => panic!("unexpected validation result"),
    }
}

#[test]
fn validation_passes_are_global_and_preserve_error_arguments() {
    let known = HashSet::from([1]);
    let check = |ids: &[i64]| validate(ids, &known, |id| id == 1 || id == 2, |id| (id == 1).then_some(1.0));
    assert_error(check(&[i64::MAX, i64::MAX]), messages::MSG_SKILL_PURCHASE_UNKNOWN_ERROR, vec![]);
    assert_error(check(&[2, i64::MAX]), messages::MSG_ITEM_NOT_A_SKILL, vec![("skillName".into(), Value::Int(i64::MAX))]);
    assert_error(check(&[1, 2]), messages::MSG_SKILL_UNAVAILABLE_FOR_PURCHASE, vec![("type".into(), Value::Int(2))]);
    assert_error(check(&[1]), messages::MSG_CHARACTER_ALREADY_KNOWS_SKILL, vec![("skillName".into(), Value::Int(1))]);
}

#[test]
fn prices_are_rounded_per_skill_and_unavailable_data_is_rejected() {
    let price = |base| purchase_price(Some(true), None, true, base);
    assert_eq!(price(Some(0.005)), Some(0.01));
    assert_eq!(price(Some(0.0)), Some(0.0));
    assert_eq!(price(Some(100.0)), Some(130.0));
    for base in [None, Some(-1.0), Some(f64::NAN), Some(f64::INFINITY), Some(f64::NEG_INFINITY), Some(f64::MAX)] {
        assert_eq!(price(base), None);
    }
    for group in [GROUP_CLOUD_COMPUTING, GROUP_SHIP_ADAPTION, GROUP_CHARACTER_ENHANCEMENT] {
        assert_eq!(purchase_price(Some(true), Some(group), true, Some(1.0)), None);
    }
    assert_eq!(purchase_price(Some(false), None, true, Some(1.0)), None);
    assert_eq!(purchase_price(None, None, true, Some(1.0)), None);
    assert_eq!(purchase_price(Some(true), None, false, Some(1.0)), None);
    let (_, total) = validate(&[1, 2], &HashSet::new(), |_| true, |_| price(Some(0.005))).unwrap();
    assert_eq!(total, 0.02);
}

#[test]
fn validation_normalizes_the_sum_of_rounded_prices() {
    let (_, total) = validate(&[1, 2], &HashSet::new(), |_| true, |id| Some(if id == 1 { 0.1 } else { 0.2 })).unwrap();
    assert_eq!(total, 0.3);
}
#[test]
fn request_requires_one_integer_list_and_empty_keywords() {
    let kwargs = Value::Dict(vec![]);
    assert!(parse(&[Value::list([])], &kwargs).unwrap_or_else(|_| panic!("empty list rejected")).is_empty());
    assert_eq!(parse(&[Value::list([Value::Int(i64::MAX)])], &kwargs).unwrap_or_else(|_| panic!("integer rejected")), vec![i64::MAX]);
    for args in [vec![], vec![Value::tuple([])], vec![Value::Dict(vec![])], vec![Value::Bool(true)], vec![Value::unicode("1")], vec![Value::list([Value::Float(1.0)])], vec![Value::list([Value::Bool(true)])], vec![Value::list([Value::unicode("1")])], vec![Value::list([Value::list([])])], vec![Value::list([]), Value::None]] {
        assert!(parse(&args, &kwargs).is_err());
    }
    assert!(parse(&[Value::list([])], &Value::dict([("x", Value::Int(1))])).is_err());
    assert!(parse(&[Value::list([])], &Value::Bool(false)).is_err());
}
