use super::*;
#[test]
fn checked_purchase_arithmetic() {
    for (offer, ty, quantity, price, count) in [
        (0, 1, 1, 1, 1), (1, 0, 1, 1, 1), (1, 1, 0, 1, 1),
        (1, 1, -1, 1, 1), (1, 1, 1, -1, 1), (1, 1, 1, 1, 0),
        (1, 1, 1, 1, -1), (i64::from(i32::MAX) + 1, 1, 1, 1, 1),
        (1, 1, i64::MAX, 1, 2),
        (1, 1, 1, i64::MAX, 2),
    ] {
        assert!(Purchase::new(offer, ty, quantity, price, count).is_none());
    }
    let p = Purchase::new(7, 8, 3, 11, 4).unwrap();
    assert_eq!((p.offer_id, p.type_id, p.count, p.cost, p.delivery), (7, 8, 4, 44, 12));
    assert!(Purchase::new(1, 1, 1, 0, 1).is_some());
    for quantity in [i64::from(i32::MAX) + 1, 1_i64 << 32, (1_i64 << 53) + 1, i64::MAX] {
        assert_eq!(Purchase::new(1, 1, quantity, 0, 1).unwrap().delivery, quantity);
        assert_eq!(Purchase::new(1, 1, 1, 0, quantity).unwrap().count, quantity);
    }
}

