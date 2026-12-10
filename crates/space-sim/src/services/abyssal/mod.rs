//! Ordinary Abyss business operations behind the six exact Lua-owned RPCs.
//! Mirrors `abyss/client/abyssal_service.py` and the spawn-report devtool.
//! Uses retained startup content, game.abyss_* identities and the existing
//! transfer, combat, loss and inventory owners; no alternate movement or reward
//! engine is provided. Reconnect preserves live actors; restart evacuates them.
pub(crate) mod access;
pub(crate) mod entry;
pub(crate) mod transfer;
pub(crate) mod death;
pub(crate) mod presence;
pub mod evacuation;
pub(crate) mod encounter;
pub(crate) mod notifications;

use infinity_service::call::CallError;
use marshal::Value;

/// Client `abyss/error.py`: the server returns the actual errors list.
pub(crate) fn refusal(code: i64) -> CallError {
    CallError::User { msg: infinity_core::messages::MSG_ABYSS_ERROR.into(), dict: vec![("errors".into(),
        Value::List(vec![Value::tuple([Value::Int(code), Value::Tuple(Vec::new())])]))] }
}
/// `abyss/error.py`: an unavailable or stale action.
pub(crate) const INVALID:i64=22;
/// `abyss/error.py`: reserved room capacity refusal.
pub(crate) const CAPACITY:i64=33;
/// `abyss/error.py`: exact client refusal identifiers.
pub(crate) const ALREADY_ACTIVE:i64=1;
pub(crate) const KEY_TYPE:i64=3;
pub(crate) const KEY_OWNER:i64=4;
pub(crate) const SHIP_TYPE:i64=5;
pub(crate) const KEY_REACH:i64=6;
pub(crate) const KEY_MISSING:i64=7;
pub(crate) const PROXIMITY:i64=8;
pub(crate) const PVP:i64=9;
pub(crate) const SAFETY:i64=10;
pub(crate) const SESSION_CHANGING:i64=11;
pub(crate) const IN_DUNGEON:i64=12;
pub(crate) const WARPING:i64=14;
pub(crate) const CLOAKED:i64=15;
pub(crate) const DOCKED:i64=16;
pub(crate) const SCRAMBLED:i64=20;
pub(crate) const SHIP_MISSING:i64=21;
pub(crate) const NOT_IN_FLEET:i64=23;
pub(crate) const NOT_SAME_FLEET:i64=25;
pub(crate) const ENTRANCE_CLOSED:i64=28;
pub(crate) const ENTRANCE_RANGE:i64=29;
pub(crate) const ENTRANCE_MISSING:i64=30;
pub(crate) const KEY_AMOUNT:i64=31;
pub(crate) const SECURE_SYSTEM:i64=36;

#[cfg(all(test, feature = "tests-services", feature = "tests-content", feature = "tests-combat", feature = "tests-ships"))]
mod tests;
