//! Operator policy for the in-memory safe ship logoff countdown.
//! Mirrors the safeLogoffTimer.py simulation-time countdown, defaulting to
//! thirty seconds. No timer survives process restart or loads a database row.

use anyhow::Result;
use serde::Deserialize;

#[derive(Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SafeLogoffConfig {
    /// Server countdown policy in simulation seconds; default 30.
    pub countdown_seconds: i64,
}

impl Default for SafeLogoffConfig {
    fn default() -> Self { Self { countdown_seconds: 30 } }
}

impl SafeLogoffConfig {
    pub(super) fn validate(&self) -> Result<()> {
        anyhow::ensure!(self.countdown_seconds > 0, "safe_logoff.countdown_seconds must be positive");
        super::duration("safe_logoff.countdown_seconds", self.countdown_seconds,
            infinity_core::consts::FILETIME_SECOND, true)
    }
}
