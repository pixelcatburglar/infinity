use super::*;
use super::super::{TYPE_AUCTION, TYPE_COURIER, TYPE_ITEM_EXCHANGE};

fn assert_fees(fees: Fees, sales_tax: i128, rate: i128, broker: i128, deposit: i128) {
    assert_eq!(fees.sales_tax, sales_tax);
    assert_eq!(fees.sales_tax_rate, rate);
    assert_eq!(fees.brokers_fee, broker);
    assert_eq!(fees.deposit, deposit);
}

#[test]
fn minimum_exchange_fees() {
    assert_fees(calculate(TYPE_ITEM_EXCHANGE, false, 100, 0, 1440, 0, 0), 1000000, 10000, 1000000, 10000000);
}

#[test]
fn auction_three_days_with_maximum_skills() {
    assert_fees(calculate(TYPE_AUCTION, false, 1000000000, 0, 4320, 5, 5), 5000000, 5000, 3300000, 10000000);
}

#[test]
fn courier_uses_reward_and_reduced_minimum() {
    assert_fees(calculate(TYPE_COURIER, false, 0, 100000000, 4320, 5, 5), 1000000, 500, 1100000, 1000000);
}

#[test]
fn private_contract_ignores_public_fees() {
    assert_fees(calculate(TYPE_COURIER, true, 100000000000, 0, 4320, 5, 5), 0, 0, 1000000, 0);
}

#[test]
fn maximum_skill_caps_apply_before_duration_multiplier() {
    assert_fees(calculate(TYPE_ITEM_EXCHANGE, false, 100000000000000, 0, 1440, 5, 5), 50000000000, 5000, 7500000000, 10000000000);
}

#[test]
fn broker_truncates_before_applying_additional_days() {
    assert_fees(calculate(TYPE_AUCTION, false, 250032550, 0, 4320, 0, 0), 2500300, 10000, 1100110, 10000000);
}

#[test]
fn duration_uses_truncated_whole_days_including_subday() {
    let subday = calculate(TYPE_AUCTION, false, 1000000000, 0, 720, 0, 0);
    let fractional = calculate(TYPE_AUCTION, false, 1000000000, 0, 3600, 0, 0);
    assert_eq!(subday.brokers_fee, 3800000);
    assert_eq!(fractional.brokers_fee, 4200000);
}

#[test]
fn larger_of_price_and_reward_sets_public_base() {
    let price = calculate(TYPE_ITEM_EXCHANGE, false, 2000000000, 300000000, 1440, 0, 0);
    let reward = calculate(TYPE_ITEM_EXCHANGE, false, 300000000, 2000000000, 1440, 0, 0);
    assert_fees(price, 20000000, 10000, 8000000, 20000000);
    assert_fees(reward, 20000000, 10000, 8000000, 20000000);
}

#[test]
fn unskilled_caps_and_intermediate_skills() {
    assert_fees(calculate(TYPE_ITEM_EXCHANGE, false, 100000000000000, 0, 1440, 0, 0), 100000000000, 10000, 10000000000, 10000000000);
    assert_fees(calculate(TYPE_ITEM_EXCHANGE, false, 2000000000, 0, 1440, 2, 3), 16000000, 8000, 6800000, 20000000);
}

#[test]
fn settlement_uses_creation_time_tax_terms() {
    let public = calculate(TYPE_AUCTION, false, 100, 0, 1440, 5, 0);
    assert_eq!(public.sales_tax_maximum, 50000000000);
    assert_eq!(sales_tax_amount(100, public.sales_tax_rate, public.sales_tax_maximum), 1000000);
    assert_eq!(sales_tax_amount(250032550, public.sales_tax_rate, public.sales_tax_maximum), 1250100);
    assert_eq!(sales_tax_amount(100000000000000, public.sales_tax_rate, public.sales_tax_maximum), 50000000000);
    let private = calculate(TYPE_AUCTION, true, 100, 0, 1440, 5, 0);
    assert_eq!(private.sales_tax_maximum, 0);
    assert_eq!(sales_tax_amount(100000000, private.sales_tax_rate, private.sales_tax_maximum), 0);
    assert_eq!(sales_tax_amount(100000000, 0, 50000000000), 0);
}

#[test]
fn exact_cent_fee_boundary_and_numeric_maximum() {
    let below = calculate(TYPE_AUCTION, false, 250_024_999, 0, 4320, 0, 0);
    let at = calculate(TYPE_AUCTION, false, 250_025_000, 0, 4320, 0, 0);
    assert_eq!((below.brokers_fee, at.brokers_fee), (1_100_000, 1_100_110));
    let maximum = infinity_core::isk::IskAmount::parse_decimal("9999999999999999999999999999999999.99").unwrap().cents();
    let fees = calculate(TYPE_ITEM_EXCHANGE, false, maximum, 0, 1440, 5, 5);
    assert_eq!((fees.sales_tax, fees.brokers_fee, fees.deposit), (50_000_000_000, 7_500_000_000, 10_000_000_000));
}
