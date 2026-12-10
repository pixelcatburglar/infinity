//! Exact nonnegative binary-scaled progress with cent-denominated deductions.
//! Server-authored arithmetic; callers supply frozen prices, quantities and policy scalars.
//! No client protocol, tables, component selection or wallet authority lives here.
//! The denominator is always 25, not a general rational engine; operations outside
//! the fixed exact grid fail rather than rounding or silently saturating.

use super::{BinaryAmount, WORD_BITS, add_limbs};
use crate::isk::IskAmount;
use serde::{Deserialize, Serialize};

// Two minimum binary64 quanta multiplied; cents add only the odd denominator 25.
const QUANTUM: i16 = -2148;
const DENOMINATOR: u64 = 25;
// A BinaryAmount is <2^1088. Price * i64 quantity * u64 component count,
// then a BinaryAmount scalar and denominator 25 need <4456 numerator bits.
// Keep this cold carrier separate: ExactBinarySum's layout and cost are unchanged.
const WORDS: usize = 70;
const BITS: usize = WORDS * WORD_BITS;
const DECIMAL_DIGITS: usize = 1349; // ceil(4480 * log10(2)).
const INTEGER_SHIFT: usize = (-QUANTUM) as usize;

/// Exact value `coefficient * 2^exponent / 25`. Nonzero coefficients are odd;
/// the fixed denominator is deliberately not reduced, giving one encoding per value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RationalAmount {
    pub coefficient: String,
    pub exponent: i16,
}

impl Default for RationalAmount {
    fn default() -> Self { Self::zero() }
}

impl RationalAmount {
    pub fn zero() -> Self { Self { coefficient: "0".into(), exponent: 0 } }
    pub fn from_units(value: u64) -> Self { Wide::units(value).amount() }
    pub fn from_binary(value: &BinaryAmount) -> anyhow::Result<Self> {
        Ok(Wide::binary(value)?.amount())
    }
    pub fn validate(&self) -> anyhow::Result<()> { Wide::parse(self).map(|_| ()) }
    pub fn checked_add(&self, other: &Self) -> anyhow::Result<Self> {
        let mut sum = Wide::parse(self)?;
        sum.add(&Wide::parse(other)?)?;
        Ok(sum.amount())
    }
    /// Exact binary scaling. A result outside the grid is rejected, never rounded.
    pub fn checked_mul_binary(&self, scalar: &BinaryAmount) -> anyhow::Result<Self> {
        Ok(Wide::parse(self)?.scaled(scalar)?.amount())
    }
    /// Applies one policy-selected whole-unit ceiling before cumulative flooring.
    pub fn capped(&self, cap: u64) -> anyhow::Result<Self> {
        let value = Wide::parse(self)?;
        let ceiling = Wide::units(cap);
        Ok(if value.cmp(&ceiling).is_gt() { ceiling } else { value }.amount())
    }
}

/// `max(0, sum(unit_price * destroyed_quantity) - npc_insurance) * scalar`.
/// Callers select components; negative quantities or insurance are invalid inputs.
/// Quantity multiplication is word arithmetic, never repeated addition.
pub fn loss_progress<'a>(
    components: impl IntoIterator<Item = (&'a BinaryAmount, i64)>,
    npc_insurance: IskAmount,
    scalar: &BinaryAmount,
) -> anyhow::Result<RationalAmount> {
    anyhow::ensure!(!npc_insurance.is_negative(), "negative insurance");
    let mut sum = Wide::default();
    for (price, quantity) in components {
        anyhow::ensure!(quantity >= 0, "negative destroyed quantity");
        let mut component = Wide::binary(price)?;
        component.mul_word(quantity as u64)?;
        sum.add(&component)?;
    }
    // cents / 100 = cents * 2^-2 / 25, with no nearest-cent projection.
    let cents = npc_insurance.cents() as u128;
    let mut insurance = Wide::default();
    insurance.0[0] = cents as u64;
    insurance.0[1] = (cents >> WORD_BITS) as u64;
    insurance = insurance.shifted(INTEGER_SHIFT - 2)?;
    if sum.cmp(&insurance).is_gt() { sum.subtract(&insurance); }
    else { sum = Wide::default(); }
    Ok(sum.scaled(scalar)?.amount())
}

pub fn validate_remainder(remainder: &RationalAmount) -> anyhow::Result<()> {
    anyhow::ensure!(Wide::parse(remainder)?.cmp(&Wide::units(1)).is_lt(), "remainder must be less than one");
    Ok(())
}

/// Adds one already action/person-capped increment; floors only the cumulative
/// exact sum. Reaching the remaining target discards carry, as no rights remain.
pub fn accumulate_capped(
    remainder: &RationalAmount, increment: &RationalAmount, remaining: u64,
) -> anyhow::Result<(u64, RationalAmount)> {
    let fraction = Wide::parse(remainder)?;
    anyhow::ensure!(fraction.cmp(&Wide::units(1)).is_lt(), "remainder must be less than one");
    let mut sum = Wide::parse(increment)?;
    let ceiling = Wide::units(remaining);
    if sum.cmp(&ceiling).is_ge() { return Ok((remaining, RationalAmount::zero())); }
    // sum < u64 ceiling, so adding a fraction cannot overflow the fixed grid.
    sum.add(&fraction)?;
    if sum.cmp(&ceiling).is_ge() { return Ok((remaining, RationalAmount::zero())); }
    let mut quotient = sum.clone();
    quotient.div_word(DENOMINATOR);
    let word = INTEGER_SHIFT / WORD_BITS;
    let offset = INTEGER_SHIFT % WORD_BITS;
    let units = (quotient.0[word] >> offset) | (quotient.0[word + 1] << (WORD_BITS - offset));
    sum.subtract(&Wide::units(units));
    Ok((units, sum.amount()))
}

#[derive(Clone)]
struct Wide([u64; WORDS]);
impl Default for Wide {
    fn default() -> Self { Self([0; WORDS]) }
}
impl Wide {
    fn cmp(&self, rhs: &Self) -> std::cmp::Ordering { self.0.iter().rev().cmp(rhs.0.iter().rev()) }
    fn units(value: u64) -> Self {
        let mut result = Self::default();
        let numerator = value as u128 * DENOMINATOR as u128;
        let word = INTEGER_SHIFT / WORD_BITS;
        let offset = INTEGER_SHIFT % WORD_BITS;
        result.0[word] = (numerator << offset) as u64;
        result.0[word + 1] = (numerator >> (WORD_BITS - offset)) as u64;
        result
    }
    fn binary(value: &BinaryAmount) -> anyhow::Result<Self> {
        let parsed = super::parse(value)?;
        let mut result = Self::default();
        result.0[..super::LIMBS].copy_from_slice(&parsed.limbs);
        result.mul_word(DENOMINATOR)?;
        result.shifted((super::QUANTUM_EXPONENT - QUANTUM) as usize)
    }
    fn add(&mut self, rhs: &Self) -> anyhow::Result<()> {
        anyhow::ensure!(add_limbs(&mut self.0, &rhs.0) == 0, "rational addition overflow");
        Ok(())
    }
    fn mul_word(&mut self, factor: u64) -> anyhow::Result<()> {
        let mut carry = 0_u128;
        for word in &mut self.0 {
            let n = *word as u128 * factor as u128 + carry;
            *word = n as u64;
            carry = n >> WORD_BITS;
        }
        anyhow::ensure!(carry == 0, "rational multiplication overflow");
        Ok(())
    }
    fn shifted(&self, shift: usize) -> anyhow::Result<Self> {
        let mut result = Self::default();
        let words = shift / WORD_BITS;
        let offset = shift % WORD_BITS;
        for (i, &value) in self.0.iter().enumerate().filter(|(_, v)| **v != 0) {
            anyhow::ensure!(i + words < WORDS, "rational shift overflow");
            result.0[i + words] |= value << offset;
            if offset != 0 {
                let high = value >> (WORD_BITS - offset);
                if high != 0 {
                    anyhow::ensure!(i + words + 1 < WORDS, "rational shift overflow");
                    result.0[i + words + 1] |= high;
                }
            }
        }
        Ok(result)
    }
    fn subtract(&mut self, rhs: &Self) {
        let mut borrow = false;
        for (left, right) in self.0.iter_mut().zip(&rhs.0) {
            let (value, b1) = left.overflowing_sub(*right);
            let (value, b2) = value.overflowing_sub(u64::from(borrow));
            *left = value;
            borrow = b1 || b2;
        }
        debug_assert!(!borrow);
    }
    fn div_word(&mut self, divisor: u64) -> u64 {
        let mut remainder = 0_u128;
        for word in self.0.iter_mut().rev() {
            let n = (remainder << WORD_BITS) | *word as u128;
            *word = (n / divisor as u128) as u64;
            remainder = n % divisor as u128;
        }
        remainder as u64
    }
    fn scaled(&self, scalar: &BinaryAmount) -> anyhow::Result<Self> {
        let scalar = super::parse(scalar)?;
        let mut product = [0_u64; WORDS + super::LIMBS];
        for (i, &left) in self.0.iter().enumerate().filter(|(_, w)| **w != 0) {
            let mut carry = 0_u128;
            for (j, &right) in scalar.limbs.iter().enumerate() {
                let n = left as u128 * right as u128 + product[i + j] as u128 + carry;
                product[i + j] = n as u64;
                carry = n >> WORD_BITS;
            }
            product[i + super::LIMBS] = carry as u64;
        }
        let shift = (-super::QUANTUM_EXPONENT) as usize;
        let word = shift / WORD_BITS;
        let offset = shift % WORD_BITS;
        anyhow::ensure!(product[..word].iter().all(|&v| v == 0) && product[word] & ((1_u64 << offset) - 1) == 0, "rational scale below exact quantum");
        let mut result = Self::default();
        for (i, value) in result.0.iter_mut().enumerate() {
            *value = product[i + word] >> offset;
            if i + word + 1 < product.len() { *value |= product[i + word + 1] << (WORD_BITS - offset); }
        }
        let end = WORDS + word;
        anyhow::ensure!(product[end] >> offset == 0 && product[end + 1..].iter().all(|&v| v == 0), "rational scale overflow");
        Ok(result)
    }
    fn parse(value: &RationalAmount) -> anyhow::Result<Self> {
        let digits = value.coefficient.as_bytes();
        anyhow::ensure!(!digits.is_empty() && digits.len() <= DECIMAL_DIGITS && digits.iter().all(u8::is_ascii_digit), "invalid rational coefficient");
        if digits == b"0" {
            anyhow::ensure!(value.exponent == 0, "invalid rational zero");
            return Ok(Self::default());
        }
        anyhow::ensure!(digits[0] != b'0' && (digits[digits.len() - 1] - b'0') % 2 == 1, "noncanonical rational coefficient");
        anyhow::ensure!((QUANTUM..=QUANTUM + BITS as i16 - 1).contains(&value.exponent), "invalid rational exponent");
        let mut result = Self::default();
        for digit in digits {
            result.mul_word(super::DECIMAL_RADIX as u64)?;
            let mut carry = (digit - b'0') as u128;
            for word in &mut result.0 {
                let n = *word as u128 + carry;
                *word = n as u64;
                carry = n >> WORD_BITS;
                if carry == 0 { break; }
            }
            anyhow::ensure!(carry == 0, "rational coefficient overflow");
        }
        result.shifted((value.exponent - QUANTUM) as usize)
    }
    fn amount(&self) -> RationalAmount {
        let Some(first) = self.0.iter().position(|&w| w != 0) else { return RationalAmount::zero(); };
        let shift = first * WORD_BITS + self.0[first].trailing_zeros() as usize;
        let mut coefficient = Self::default();
        for (i, word) in coefficient.0.iter_mut().enumerate().take(WORDS - first) {
            *word = self.0[i + first] >> (shift % WORD_BITS);
            if shift % WORD_BITS != 0 && i + first + 1 < WORDS {
                *word |= self.0[i + first + 1] << (WORD_BITS - shift % WORD_BITS);
            }
        }
        let mut digits = Vec::with_capacity(DECIMAL_DIGITS);
        while coefficient.0.iter().any(|&w| w != 0) { digits.push(b'0' + coefficient.div_word(super::DECIMAL_RADIX as u64) as u8); }
        digits.reverse();
        RationalAmount { coefficient: String::from_utf8(digits).expect("decimal digits"), exponent: QUANTUM + shift as i16 }
    }
}

#[cfg(test)] mod tests;
