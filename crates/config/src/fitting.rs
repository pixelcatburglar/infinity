//! Station multi-fitting request limits, sourced from operator TOML.
//! Client fitting rules remain in dogma and the SDE.
use anyhow::Result;
use serde::Deserialize;

#[derive(Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FittingConfig {
    /// Server policy: maximum hulls assembled and fitted by one request.
    pub max_ships_per_request: i64,
}

impl Default for FittingConfig {
    fn default() -> Self { Self { max_ships_per_request: 30 } }
}

impl FittingConfig {
    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(self.max_ships_per_request > 0, "game.fitting.max_ships_per_request must be positive");
        Ok(())
    }
}
