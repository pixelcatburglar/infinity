//! Pure skill business assertions without server runtime fixtures.
use super::*;
fn values(values: [i64; 5]) -> Value {
    Value::Dict(CHAR_ATTRIBUTES.into_iter().zip(values).map(|(id, value)| (Value::Int(id), Value::Int(value))).collect())
}
#[test]
fn exact_integer_attributes_and_total_are_required() {
    assert_eq!(parse(&values([17, 17, 17, 21, 27])), Ok([17, 17, 17, 21, 27]));
    assert_eq!(parse(&values([16, 18, 17, 21, 27])), Err(Invalid::Low));
    assert_eq!(parse(&values([28, 17, 17, 20, 17])), Err(Invalid::High));
    assert_eq!(parse(&values([17, 17, 17, 20, 27])), Err(Invalid::Misallocated));
    let mut duplicate = match values([17, 17, 17, 21, 27]) { Value::Dict(pairs) => pairs, _ => unreachable!() };
    duplicate[1].0 = Value::Int(CHAR_ATTRIBUTES[0]);
    assert_eq!(parse(&Value::Dict(duplicate)), Err(Invalid::Malformed));
    let mut unknown = match values([17, 17, 17, 21, 27]) { Value::Dict(pairs) => pairs, _ => unreachable!() };
    unknown[0].0 = Value::Int(999);
    assert_eq!(parse(&Value::Dict(unknown)), Err(Invalid::Malformed));
    let mut float = match values([17, 17, 17, 21, 27]) { Value::Dict(pairs) => pairs, _ => unreachable!() };
    float[0].1 = Value::Float(f64::NAN);
    assert_eq!(parse(&Value::Dict(float)), Err(Invalid::Malformed));
    for (reason, expected) in [(Invalid::Low, infinity_core::messages::MSG_RESPEC_ATTRIBUTES_TOO_LOW), (Invalid::High, infinity_core::messages::MSG_RESPEC_ATTRIBUTES_TOO_HIGH), (Invalid::Misallocated, infinity_core::messages::MSG_RESPEC_ATTRIBUTES_MISALLOCATED)] {
        match invalid_error(reason) { CallError::User { msg, dict } => { assert_eq!(msg, expected); assert!(dict.is_empty()); }, _ => panic!("expected user error") }
    }
}

#[test]
fn shuffled_wire_attributes_follow_remap_order() {
    let value = Value::Dict(vec![
        (Value::Int(168), Value::Int(25)),
        (Value::Int(165), Value::Int(18)),
        (Value::Int(167), Value::Int(20)),
        (Value::Int(164), Value::Int(17)),
        (Value::Int(166), Value::Int(19)),
    ]);
    assert_eq!(parse(&value), Ok([17, 18, 19, 20, 25]));
}
#[test]
fn gm_value_rounds_and_bounds_after_rounding() {
    for (value, base) in [(0.0, 0), (0.5, 1), (19.4, 19), (i32::MAX as f64 + 0.4, i32::MAX)] {
        assert_eq!(rounded_gm_base(value).unwrap_or_else(|_| panic!("{value}")), base);
    }
    for value in [-0.1, f64::NAN, f64::INFINITY, i32::MAX as f64 + 0.5, 1e30] {
        assert!(matches!(rounded_gm_base(value), Err(CallError::User { .. })), "{value}");
    }
}
