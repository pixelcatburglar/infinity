use super::*;
#[test]
fn opening_response_shapes_are_exact() {
    let opening = receipt::Opening {
        source_item_id: 1, amount: 1, stack_response: false, selected: Some(9001),
        rewards: vec![(41, 9001, i64::from(i32::MAX) + 1)],
    };
    assert_eq!(reply(&opening), Value::list([Value::tuple([
        Value::Int(41), Value::Int(9001), Value::Int(i64::from(i32::MAX) + 1),
    ])]));
    let stack = receipt::Opening { amount: 30, stack_response: true, selected: None, ..opening };
    assert_eq!(reply(&stack), Value::tuple([Value::Int(30), Value::Int(30)]));
}

#[test]
fn reward_quantity_checks_multiplication_and_inventory_range() {
    for (per_open, amount, expected) in [
        (i64::from(i32::MAX), 1, Some(i64::from(i32::MAX))),
        (i64::from(i32::MAX / 2), 2, Some(i64::from(i32::MAX - 1))),
        (i64::from(i32::MAX), 2, Some(i64::from(i32::MAX) * 2)),
        (i64::MAX, 2, None),
    ] {
        assert_eq!(reward_quantity(per_open, amount), expected);
    }
}

