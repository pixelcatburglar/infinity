//! Deterministic per-unit stack outcomes across the bounded-block boundary.
use super::super::drops::dropped_units;

#[test]
fn frozen_draws_preserve_bounds_and_extreme_probabilities() {
    let block_units = 1_i64 << 52;
    let seed = 117;
    for quantity in [1, 19, block_units - 1, block_units, block_units + 1, i64::MAX] {
        let dropped = dropped_units(seed, 7, quantity, 0.5);
        assert!((0..=quantity).contains(&dropped));
        assert_eq!(dropped, dropped_units(seed, 7, quantity, 0.5));
    }
    assert_eq!(dropped_units(seed, 7, 4096, 0.0), 0);
    assert_eq!(dropped_units(seed, 7, 4096, 1.0), 4096);
}
