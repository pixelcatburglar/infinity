//! Ship-tree class projection stays independent of inventory grouping.
use super::*;
use infinity_core::consts::CATEGORY_SHIP;

#[test]
fn native_ship_classes_preserve_group_independence_and_absence() {
    let row = |type_id, group_id, category_id, ship_class| dao::TypeRow {
        type_id, group_id: Some(group_id), category_id, ship_class,
        name: None, lower_name: None, mass: None, capacity: None, volume: None,
        radius: None, portion_size: None, base_price: None, published: None,
        market_group_id: None, race_id: None, icon_id: None, meta_level: None,
    };
    let types = Types::from_rows(vec![
        row(1, 10, Some(CATEGORY_SHIP), Some(100)),
        row(2, 10, Some(CATEGORY_SHIP), Some(200)),
        row(3, 20, Some(CATEGORY_SHIP), Some(100)),
        row(4, 10, None, None),
        row(5, 10, Some(CATEGORY_SHIP), None),
    ], vec![], vec![], vec![], vec![], vec![]);
    assert_eq!(types.ship_class(1), Some(100));
    assert_eq!(types.ship_class(2), Some(200));
    assert_eq!(types.ship_class(3), Some(100));
    assert_eq!(types.ship_class(4), None);
    assert_eq!(types.ship_class(5), None);
    assert_eq!(types.ship_class(6), None);
    assert_eq!(types.iter().filter(|ty| ty.ship_class == Some(100))
        .map(|ty| ty.type_id).collect::<Vec<_>>(), vec![1, 3]);
    assert_eq!(types.group_types(10), &[1, 2, 4, 5]);
}
