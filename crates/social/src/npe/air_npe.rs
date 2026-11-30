//! AIR NPE state for storylines.client.airnpe, stored in game.air_npe_state.
//! The tutorial itself is unavailable; absent state defaults to skipped.

use infinity_service::call::{db_err, CallError};
use infinity_storage::Executor;
use infinity_core::time::filetime_now;

/// storylines.common.airnpeconstants.AirNpeState.SKIPPED (ACTIVE = 1, COMPLETED = 2).
const STATE_SKIPPED: i16 = 3;

/// A character's tutorial state: stored, else SKIPPED (the tutorial is never offered).
pub async fn state_of(db: &(impl Executor + ?Sized), char_id: i64) -> Result<i16, CallError> {
    Ok(infinity_storage::dao::npe::state_of(db, char_id)
        .await
        .map_err(db_err)?
        .map(|r| r.state)
        .unwrap_or(STATE_SKIPPED))
}

pub async fn skip(db: &(impl Executor + ?Sized), char_id: i64) -> Result<i16, CallError> {
    infinity_storage::dao::npe::set_state(db, char_id, STATE_SKIPPED, filetime_now())
        .await
        .map_err(db_err)?;
    Ok(STATE_SKIPPED)
}

