use super::*;

#[test]
fn buy_quantity_admits_wide_values_and_rejects_zero() {
    crate::tests::init_config();
    for quantity in [i64::from(i32::MAX) + 1, 1_i64 << 32, (1_i64 << 53) + 1, i64::MAX] {
        let request = BuyRequest { station_id: 1, type_id: 1, price: 1.0, quantity, range: RANGE_STATION, min_volume: 1, duration: 0, expected_brokers_fee: None };
        assert!(validate_buy(request).is_ok());
        assert!(validate_buy(BuyRequest { quantity: 0, ..request }).is_err());
    }
}
