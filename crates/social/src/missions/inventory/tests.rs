use super::*;
use infinity_storage::dao::items::loading::Item;

#[test]
fn cargo_plan_preserves_wide_stacks_and_input_order() {
    let item = |id, quantity, singleton| Item { item_id: id, type_id: 1, owner_id: 1, location_id: 1, flag_id: FLAG_HANGAR, quantity, singleton, group_id: 0, category_id: 0, custom_info: None, binding_owner: None };
    let items = [item(1, i64::MAX, false), item(2, i64::MAX, false)];
    let changes = plan_items(&items, 10).unwrap();
    assert_eq!(changes[&1].quantity, Some(i64::MAX - 10));
    assert_eq!(changes.len(), 1);
    assert!(plan_items(&items, 0).is_err());
    assert!(plan_items(&[item(1, 1, false)], 2).is_err());
    let changes = plan_items(&[item(1, i64::MAX, true), item(2, 5, false)], 3).unwrap();
    assert_eq!(changes[&1].quantity, None);
    assert_eq!(changes[&2].quantity, Some(3));
}
