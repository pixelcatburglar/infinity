//! Pure exact-progress regression: subcent net insurance/scalar carry and wide quantities.
//! Server-authored values only; no client, database or wallet integration is exercised.

use super::*;

#[test]
fn insured_subcent_carry_and_wide_quantity_floor() -> anyhow::Result<()> {
    let price = BinaryAmount { coefficient: "1".into(), exponent: -6 };
    let scalar = BinaryAmount { coefficient: "1".into(), exponent: 7 };
    let insurance = IskAmount::parse_decimal("0.01")?;
    // (1/64 - 1/100) * 128 = 18/25, not a rounded cent quote.
    let increment = loss_progress([(&price, 1)], insurance, &scalar)?;
    let (first, carry) = accumulate_capped(&RationalAmount::zero(), &increment, 10)?;
    assert_eq!(first, 0);
    assert_eq!(carry, RationalAmount { coefficient: "9".into(), exponent: 1 });
    let (second, carry) = accumulate_capped(&carry, &increment, 10)?;
    assert_eq!(second, 1);
    assert_eq!(carry, RationalAmount { coefficient: "11".into(), exponent: 0 });
    validate_remainder(&carry)?;

    let half = BinaryAmount { coefficient: "1".into(), exponent: -1 };
    let one = BinaryAmount { coefficient: "1".into(), exponent: 0 };
    let wide = loss_progress([(&half, i64::MAX)], IskAmount::ZERO, &one)?;
    let (units, carry) = accumulate_capped(&RationalAmount::zero(), &wide, u64::MAX)?;
    assert_eq!(units, (i64::MAX as u64) / 2);
    assert_eq!(carry, RationalAmount { coefficient: "25".into(), exponent: -1 });
    let capped = wide.capped(3)?;
    assert_eq!(accumulate_capped(&carry, &capped, 3)?, (3, RationalAmount::zero()));
    Ok(())
}
