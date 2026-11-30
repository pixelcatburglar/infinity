use super::*;

fn fixture() -> Prices {
    Prices::from_rows(vec![
        Price { type_id: 30, average: f64::NAN, adjusted: 3.0 },
        Price { type_id: 10, average: 5000.0, adjusted: 4000.0 },
        Price { type_id: 20, average: 1000.0, adjusted: 900.0 },
        Price { type_id: 40, average: 0.0, adjusted: 0.0 },
        Price { type_id: 50, average: 900.0, adjusted: 800.0 },
    ])
}

#[test]
fn lookup_iteration_and_missing_keys_preserve_row_order() {
    let prices = fixture();
    assert!(prices.get(99).is_none());
    assert_eq!(prices.get(10).unwrap().adjusted, 4000.0);
    assert_eq!(prices.get(40).unwrap().average, 0.0);
    assert!(prices.get(30).unwrap().average.is_nan());
    assert_eq!(prices.iter().map(|p| p.type_id).collect::<Vec<_>>(), [30, 10, 20, 40, 50]);
}

#[test]
fn average_between_finite_bounds_and_nan_maximum() {
    let prices = fixture();
    let ids = |min: f64, max: f64| prices.average_between(min, max).map(|p| p.type_id).collect::<Vec<_>>();
    assert_eq!(ids(LOOT_MINIMUM_AVERAGE, 5000.0), [10, 20]);
    assert_eq!(ids(LOOT_MINIMUM_AVERAGE, f64::NAN), [30, 10, 20]);
}
