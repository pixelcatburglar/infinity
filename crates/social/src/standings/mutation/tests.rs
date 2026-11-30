use super::*;
#[test]
fn operation_validation_rejects_out_of_range_before_any_write() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -10.01, 10.01] {
        assert!(!valid(Operation::Set(value)), "{value} must be refused before any write");
    }
    for value in [-10.0, 0.0, 10.0] {
        assert!(valid(Operation::Set(value)));
    }
    for rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(!valid(Operation::TowardLimit(rate)), "{rate} must be refused before any write");
    }
    for rate in [-10.0, 0.0, 10.0] {
        assert!(valid(Operation::TowardLimit(rate)));
    }
}

#[test]
fn mission_rate_scales_gains_and_preserves_penalties() {
    assert_eq!(mission_rate(0.5, 1.25), 0.625);
    for rate in [0.0, -0.5] {
        assert_eq!(mission_rate(rate, 1.25), rate, "zero and negative rates must not scale");
    }
    assert!(mission_rate(0.5, f64::NAN).is_nan());
    assert_eq!(mission_rate(0.5, f64::INFINITY), f64::INFINITY);
}
