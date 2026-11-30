use super::*;
use super::fees::{adjusted_broker_rate, broker_fee, FeeRate};
use infinity_core::consts::ACCOUNT_CASH;

mod corporate_wire;
#[test]
fn station_preserves_location_and_defaults_null_owner() {
    let mut row = infinity_sde::map::Station {
        station_id: 10, type_id: None, owner_id: None, solar_system_id: Some(20),
        constellation_id: Some(30), region_id: Some(40), operation_id: None,
        x: None, y: None, z: None, security: None,
    };
    let at = market_station(&row);
    assert_eq!((at.id, at.system, at.constellation, at.region, at.owner), (10, 20, 30, 40, 0));
    row.owner_id = Some(50);
    assert_eq!(market_station(&row).owner, 50);
}

#[test]
fn broker_fee_applies_minimum_and_rounds() {
    crate::tests::init_config();
    let rate = FeeRate::from_input(0.03).unwrap();
    let amount = infinity_core::isk::IskAmount::parse_decimal;
    assert_eq!(broker_fee(rate, amount("10").unwrap()).unwrap(), amount("100").unwrap());
    assert_eq!(broker_fee(rate, amount("4001").unwrap()).unwrap(), amount("120.03").unwrap());
}

#[test]
fn broker_standings_adjust_rate_without_clamping() {
    crate::tests::init_config();
    let amount = infinity_core::isk::IskAmount::parse_decimal;
    let base = FeeRate::from_input(0.015).unwrap();
    let million = amount("1000000").unwrap();
    assert_eq!(broker_fee(adjusted_broker_rate(base, 3.0, 5.0).unwrap(), million).unwrap(), amount("13100").unwrap());
    assert_eq!(broker_fee(adjusted_broker_rate(base, 0.0, 0.0).unwrap(), million).unwrap(), amount("15000").unwrap());
    assert_eq!(broker_fee(adjusted_broker_rate(base, -3.0, -5.0).unwrap(), million).unwrap(), amount("16900").unwrap());
    let negative = adjusted_broker_rate(FeeRate::from_input(0.001).unwrap(), 3.0, 5.0).unwrap();
    assert!(negative.as_f64() < 0.0);
    assert_eq!(broker_fee(negative, million).unwrap(), amount("100").unwrap());
    assert_eq!(broker_fee(adjusted_broker_rate(base, 3.0, 5.0).unwrap(), amount("10001").unwrap()).unwrap(), amount("131.01").unwrap());
}

#[test]
fn duration_obeys_policy_and_timestamp_bounds() {
    crate::tests::init_config();
    assert!(valid_duration(90, 0));
    assert!(!valid_duration(91, 0));
    assert!(!valid_duration(-1, 0));
    assert!(!valid_duration(1, i64::MAX));
}
