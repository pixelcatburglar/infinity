//! Character and corporation wallet authority and journal storage in game tables.
//! Client presentation is handled by services; no float is used for wallet authority.
//! Corporation authorization remains in the corporation DAO.

pub mod characters;
pub mod corporations;
pub mod loyalty;
pub mod accounts;
pub mod journal;

use std::fmt;
use infinity_core::isk::AmountError;
use infinity_core::isk::IskAmount;

/// PostgreSQL numeric(36,2) maximum, used in guarded wallet writes.
const MAX_BALANCE: &str = "9999999999999999999999999999999999.99";

#[derive(Debug)]
pub enum WalletError { Db(crate::Error), Amount(AmountError) }
impl fmt::Display for WalletError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self { Self::Db(e) => e.fmt(f), Self::Amount(e) => e.fmt(f) }
    }
}
impl std::error::Error for WalletError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self { Self::Db(e) => Some(e), Self::Amount(e) => Some(e) }
    }
}
impl From<crate::Error> for WalletError { fn from(e: crate::Error) -> Self { Self::Db(e) } }
impl From<AmountError> for WalletError { fn from(e: AmountError) -> Self { Self::Amount(e) } }

#[derive(Debug, Eq, PartialEq)]
pub enum WalletMutation { Applied(IskAmount), Missing, Insufficient(IskAmount), Overflow }
fn amount(row: &tokio_postgres::Row) -> Result<IskAmount, WalletError> {
    Ok(IskAmount::parse_decimal(row.get::<_, &str>("balance"))?)
}
fn mutation(row: &tokio_postgres::Row) -> Result<WalletMutation, WalletError> {
    match row.get::<_, &str>("status") {
        "applied" => Ok(WalletMutation::Applied(amount(row)?)),
        "missing" => Ok(WalletMutation::Missing),
        "insufficient" => Ok(WalletMutation::Insufficient(amount(row)?)),
        "overflow" => Ok(WalletMutation::Overflow),
        _ => Err(AmountError.into()),
    }
}

