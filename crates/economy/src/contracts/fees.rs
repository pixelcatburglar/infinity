//! Exact-cent contract fees matching contractscommon.CalcContractFees.
//! Client fee policy truncates base fees to whole ISK before the duration multiplier.
//! Prices and fees are i128 cents; rates are integer millionths. No tables are read.
//! Faction-warfare upgrades remain level zero.
use super::TYPE_COURIER;

/// contractscommon rates represented in millionths, including courier's tenth multiplier.
pub const RATE_SCALE: i128 = 1_000_000;
/// contractscommon monetary unit and minimum/cap amounts, expressed in cents.
const CENTS_PER_ISK: i128 = 100;
const SALES_MINIMUM: i128 = 1_000_000;
const SALES_MAXIMUM: i128 = 100_000_000_000;
const BROKER_MINIMUM: i128 = 1_000_000;
const BROKER_MAXIMUM: i128 = 10_000_000_000;
const DEPOSIT_MINIMUM: i128 = 10_000_000;
const DEPOSIT_MAXIMUM: i128 = 10_000_000_000;
/// contractscommon duration units and extra-day rate (one twentieth).
const MINUTES_PER_DAY: i128 = 1440;
const EXTRA_DAY_DIVISOR: i128 = 20;
/// contractscommon.const_conSalesTax and accounting's per-level rate reduction.
const SALES_RATE: i128 = 10_000;
const ACCOUNTING_RATE_REDUCTION: i128 = 1000;
/// contractscommon accounting maximum reduction: one tenth per skill level.
const ACCOUNTING_CAP_DIVISOR: i128 = 10;
/// contractscommon.const_conBrokersFee and broker relations' per-level reduction.
const BROKER_RATE: i128 = 4000;
const BROKER_RATE_REDUCTION: i128 = 200;
/// contractscommon broker maximum reduction: one twentieth per skill level.
const BROKER_CAP_DIVISOR: i128 = 20;
/// contractscommon.const_conDeposit, expressed in millionths.
const DEPOSIT_RATE: i128 = 10_000;
/// contractscommon courier fee multiplier: one tenth of the normal public fees.
const COURIER_DIVISOR: i128 = 10;

pub struct Fees {
    pub sales_tax: i128,
    pub sales_tax_rate: i128,
    pub sales_tax_maximum: i128,
    pub brokers_fee: i128,
    pub deposit: i128,
}

// Cap before multiplication so even numeric(36,2)'s maximum cannot overflow.
// All rates are nonnegative integer millionths and every cap is a whole ISK.
fn base_fee(base: i128, rate: i128, minimum: i128, maximum: i128) -> i128 {
    if rate == 0 { return 0; }
    let capped = base.min(maximum * RATE_SCALE / rate + RATE_SCALE);
    (capped * rate / RATE_SCALE).max(minimum).min(maximum) / CENTS_PER_ISK * CENTS_PER_ISK
}

/// Apply creation-time tax terms; private contracts have rate zero.
pub fn sales_tax_amount(base: i128, rate: i128, maximum: i128) -> i128 {
    base_fee(base, rate, SALES_MINIMUM, maximum)
}

/// Caller validates nonnegative cents, supported kind and skill levels 0..=5.
pub fn calculate(kind: i32, private: bool, price: i128, reward: i128, minutes: i128, accounting: i32, broker_relations: i32) -> Fees {
    if private {
        return Fees { sales_tax: 0, sales_tax_rate: 0, sales_tax_maximum: 0, brokers_fee: BROKER_MINIMUM, deposit: 0 };
    }
    let base = price.max(reward);
    let divisor = if kind == TYPE_COURIER { COURIER_DIVISOR } else { 1 };
    let sales_tax_rate = (SALES_RATE - i128::from(accounting) * ACCOUNTING_RATE_REDUCTION) / divisor;
    let sales_tax_maximum = SALES_MAXIMUM * (ACCOUNTING_CAP_DIVISOR - i128::from(accounting)) / ACCOUNTING_CAP_DIVISOR;
    let sales_tax = sales_tax_amount(base, sales_tax_rate, sales_tax_maximum);
    let broker_rate = (BROKER_RATE - i128::from(broker_relations) * BROKER_RATE_REDUCTION) / divisor;
    let broker_cap = BROKER_MAXIMUM * (BROKER_CAP_DIVISOR - i128::from(broker_relations)) / BROKER_CAP_DIVISOR;
    let broker = base_fee(base, broker_rate, BROKER_MINIMUM, broker_cap);
    let duration = EXTRA_DAY_DIVISOR + minutes / MINUTES_PER_DAY - 1;
    // Whole-ISK truncation above is required by the client, then duration is exact cents.
    let brokers_fee = broker * duration / EXTRA_DAY_DIVISOR;
    let deposit = base_fee(base, DEPOSIT_RATE / divisor, DEPOSIT_MINIMUM / divisor, DEPOSIT_MAXIMUM);
    Fees { sales_tax, sales_tax_rate, sales_tax_maximum, brokers_fee, deposit }
}

#[cfg(test)] mod tests;
