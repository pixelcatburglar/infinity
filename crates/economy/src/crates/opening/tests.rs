use super::*;
#[test]
fn opening_response_shapes_are_exact() {
    let direct = Value::list([Value::tuple([Value::Int(41), Value::Int(9001), Value::Int(2)])]);
    assert_eq!(direct.items().unwrap()[0].items().unwrap().len(), 3);
    let stack = Value::tuple([Value::Int(30), Value::Int(30)]);
    assert_eq!(stack.items().unwrap().len(), 2);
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

