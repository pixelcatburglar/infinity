//! Character-name policy shared by creation and renaming.
//! Mirrors chooseNameSection.py validation codes and configured name boundaries.
//! Availability reads game.characters; reservation and writes belong to callers.
use infinity_service::call::{db_err, CallError};
use infinity_storage::{dao::characters, Executor};

/// Client chooseNameSection.py valid-name result.
pub const NAME_VALID: i64 = 1;
/// Client chooseNameSection.py short-name result.
pub(super) const NAME_TOO_SHORT: i64 = -1;
/// Client chooseNameSection.py long-name result.
pub(super) const NAME_TOO_LONG: i64 = -2;
/// Client chooseNameSection.py illegal-character result.
const NAME_ILLEGAL_CHARACTER: i64 = -5;
/// Client chooseNameSection.py too-many-spaces result.
pub(super) const NAME_TOO_MANY_SPACES: i64 = -6;
/// Client chooseNameSection.py consecutive-spaces result.
pub(super) const NAME_CONSECUTIVE_SPACES: i64 = -7;
/// Client chooseNameSection.py unavailable-name result.
const NAME_UNAVAILABLE: i64 = -101;

pub(super) fn name_shape_code(name: &str) -> i64 {
    let policy = &infinity_config::game().characters;
    let n = name.chars().count() as u128;
    if n < policy.name_min_len as u128 { return NAME_TOO_SHORT; }
    if n > policy.name_max_len as u128 { return NAME_TOO_LONG; }
    if !name.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-' || c == '\'') {
        return NAME_ILLEGAL_CHARACTER;
    }
    if name.contains("  ") { return NAME_CONSECUTIVE_SPACES; }
    if name.matches(' ').count() as u128 > policy.name_max_spaces as u128 {
        return NAME_TOO_MANY_SPACES;
    }
    NAME_VALID
}

pub async fn name_code(db: &(impl Executor + ?Sized), name: &str) -> Result<i64, CallError> {
    let code = name_shape_code(name);
    if code != NAME_VALID { return Ok(code); }
    let taken = characters::creation::name_taken(db, name).await.map_err(db_err)?;
    Ok(if taken { NAME_UNAVAILABLE } else { NAME_VALID })
}
