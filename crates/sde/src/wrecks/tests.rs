use super::*;

#[test]
fn race_specific_falls_back_to_zero_only_within_group() {
    let wrecks = Wrecks { mappings: HashMap::from([(10, HashMap::from([(0, 100), (2, 102)])), (20, HashMap::from([(3, 203)]))]), by_type: HashMap::new() };
    assert_eq!(wrecks.get(0, 10, 2), Some(102));
    assert_eq!(wrecks.get(0, 10, 7), Some(100));
    assert_eq!(wrecks.get(0, 20, 7), None);
    assert_eq!(wrecks.get(0, 99, 0), None);
}

#[test]
fn explicit_type_mapping_wins_over_group_and_race() {
    let wrecks = Wrecks { mappings: HashMap::from([(10, HashMap::from([(0, 100), (2, 102)]))]), by_type: HashMap::from([(7, 400)]) };
    assert_eq!(wrecks.get(7, 10, 2), Some(400));
    assert_eq!(wrecks.get(8, 10, 2), Some(102));
}

#[test]
fn published_ship_validation_preserves_wreck_and_capsule_rules() {
    use infinity_core::consts::{CATEGORY_SHIP, GROUP_CAPSULE, GROUP_WRECK};
    let row = |type_id, group_id| crate::rows::types::TypeRow {
        type_id, group_id: Some(group_id), category_id: Some(CATEGORY_SHIP), ship_class: None, published: Some(true),
        name: None, lower_name: None, mass: None, capacity: None, volume: None, radius: None,
        portion_size: None, base_price: None, market_group_id: None, race_id: None, icon_id: None, meta_level: None,
    };
    let types = crate::types::Types::from_rows(vec![row(1, 10), row(2, GROUP_CAPSULE)], vec![], vec![], vec![], vec![], vec![]);
    let empty = Wrecks::from_rows(vec![], vec![]).unwrap();
    assert_eq!(empty.validate_ships(&types).unwrap_err().to_string(), "ship type 1 has no valid wreck mapping (resolved None)");
    let mapped = Wrecks::from_rows(vec![], vec![dao::TypeWreckRow { type_id: 1, wreck_type_id: 3 }]).unwrap();
    let mut wreck = row(3, GROUP_WRECK);
    wreck.category_id = None;
    let types = crate::types::Types::from_rows(vec![row(1, 10), row(2, GROUP_CAPSULE), wreck], vec![], vec![], vec![], vec![], vec![]);
    assert!(mapped.validate_ships(&types).is_ok());
}
