//! Transfer-carried cargo projects by identity, independently of inventory order.
use super::*;
use infinity_core::consts::FLAG_CARGO;

fn item(id: i64, quantity: i64) -> Item {
    Item { item_id: id, type_id: 1, owner_id: 2, location_id: 3, flag_id: FLAG_CARGO,
        quantity, singleton: false, group_id: 0, category_id: 0, custom_info: None, binding_owner: None }
}

#[test]
fn transferred_cargo_projects_shuffled_rows_without_inventing_items() {
    let mut resident = Resident::default();
    resident.restore(vec![item(30, 3), item(10, 1), item(20, 2)]);
    let mut inventory = vec![item(20, 20), item(40, 4), item(10, 10)];
    resident.project(&mut inventory);
    assert_eq!(inventory.iter().map(|item| (item.item_id, item.quantity)).collect::<Vec<_>>(),
        vec![(20, 2), (40, 4), (10, 1)]);
}
