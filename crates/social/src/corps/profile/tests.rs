//! Private corporation profile input regressions.
use super as profile;
use marshal::Value;
#[test]
fn tax_requires_finite_unit_interval() {
    for value in [0.0, 0.25, 1.0] { assert_eq!(profile::tax(Some(&Value::Float(value))).unwrap(), value); }
    for value in [-0.01, 1.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] { assert!(profile::tax(Some(&Value::Float(value))).is_err()); }
}

#[test]
fn logo_requires_seven_optional_int32_values() {
    let mut values = vec![Value::Int(1); 6];
    values.push(Value::None);
    assert_eq!(profile::logo(&values).unwrap(), [Some(1), Some(1), Some(1), Some(1), Some(1), Some(1), None]);
    values[0] = Value::Int(i64::from(i32::MAX) + 1);
    assert!(profile::logo(&values).is_err());
    assert!(profile::logo(&values[..6]).is_err());
}
