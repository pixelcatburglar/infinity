use super::*;

#[test]
fn attributes_are_checked_and_positive_units_round_up() {
    assert!(requirement(0.0, 0.0).unwrap().is_none());
    assert!(requirement(17.0, 0.0).unwrap().is_none());
    assert_eq!(requirement(17.0, 0.01).unwrap(), Some((17, 1)));
    assert_eq!(requirement(17.0, 2.1).unwrap(), Some((17, 3)));
    for (ty, qty) in [(0.0, 1.0), (1.5, 1.0), (-1.0, 1.0), (1.0, -1.0), (f64::NAN, 0.0), (f64::INFINITY, 0.0), (f64::NEG_INFINITY, 1.0), (1.0, f64::NAN), (1.0, f64::INFINITY), (1.0, f64::NEG_INFINITY), (i32::MAX as f64 + 1.0, 1.0), (1.0, i64::MAX as f64)] {
        assert!(requirement(ty, qty).is_err(), "{ty} {qty}");
    }
}

#[test]
fn client_hold_order_uses_last_duplicate_key() {
    assert_eq!(holds(Some(GROUP_ICE_PRODUCT), HoldOrder::ClientDefault), &[FLAG_SPECIALIZED_FUEL_BAY, FLAG_CARGO]);
    assert_eq!(holds(Some(GROUP_FUEL_BLOCK), HoldOrder::ClientDefault), &[FLAG_COLONY_RESOURCES_HOLD, FLAG_CARGO]);
    assert_eq!(holds(None, HoldOrder::ClientDefault), &[FLAG_CARGO]);
}

#[test]
fn explicit_hold_order_overrides_the_client_bays() {
    let order = [infinity_core::consts::FLAG_FLEET_HANGAR, FLAG_CARGO];
    assert_eq!(holds(Some(GROUP_ICE_PRODUCT), HoldOrder::Explicit(&order)), &order);
    assert_eq!(holds(None, HoldOrder::Explicit(&order)), &order);
}
