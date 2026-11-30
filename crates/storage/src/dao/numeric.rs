//! Plain numeric(36,2) ISK text adapted to `crate::Error::Progress`.
//! Market and daily-goal rows call this after their own column reads; there is
//! no direct client mirror or query here. Domain refusals and transactions stay
//! with the owning services.
use infinity_core::isk::IskAmount;

pub fn parse_isk(value: &str) -> Result<IskAmount, crate::Error> {
    IskAmount::parse_decimal(value).map_err(|e| crate::Error::Progress(e.into()))
}

#[cfg(test)]
mod tests;
