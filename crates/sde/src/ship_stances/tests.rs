//! Protocol-table and deployed-SDE closure coverage for ship stances.
use super::*;

#[test]
fn table_round_trips_six_hulls_and_unique_modes() {
    assert_eq!(HULL_STANCES.len(), 6);
    let mut seen = std::collections::HashSet::new();
    for stances in HULL_STANCES.iter() {
        assert!(std::ptr::eq(for_hull(stances.hull_type).unwrap(), stances));
        assert_eq!(stances.modes.iter().map(|&(key, _)| key).collect::<std::collections::BTreeSet<_>>().len(), 3);
        for &(key, mode) in &stances.modes {
            assert_eq!(mode_type(stances.hull_type, key), Some(mode));
            assert_eq!(stance_for_mode(stances.hull_type, mode), Some(key));
            assert!(seen.insert(mode), "mode type {mode} shared between hulls");
        }
        assert_eq!(mode_type(stances.hull_type, 0), None);
    }
    assert_eq!(seen.len(), 18);
    assert!(for_hull(0).is_none());
    assert!(HULL_STANCES.iter().all(|s| mode_type(s.hull_type, DEFAULT_STANCE) == Some(s.modes[0].1)));
}

#[test]
fn switch_time_uses_type_value_before_dogma_default() {
    let types = Types::from_rows(vec![], vec![], vec![], vec![crate::rows::types::AttributeRow {
        type_id: 1, attribute_id: ATTR_STANCE_SWITCH_TIME, value: 0.0,
    }], vec![], vec![]);
    let dogma = Dogma::from_rows(vec![crate::rows::dogma::AttributeRow {
        attribute_id: ATTR_STANCE_SWITCH_TIME, name: None, default_value: Some(5.0), stackable: None, high_is_good: None,
    }], vec![], vec![]);
    assert_eq!(switch_time_ms(&types, &dogma, 1), Some(0.0));
    assert_eq!(switch_time_ms(&types, &dogma, 2), Some(5.0));
}
