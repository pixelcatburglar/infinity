use super::*;
#[test]
fn sale_price_rejects_unrepresentable_values() {
    assert!(sale_price(f64::NAN).is_none());
    assert!(sale_price(f64::INFINITY).is_none());
    assert!(sale_price(f64::MAX).is_none());
    assert!(sale_price(1e34).is_none());
    assert_eq!(sale_price(0.0), Some(0.0));
}

