//! Ordinary and selected native crate quotes, atomic rewards and request replay.
//! Mirrors crate controllers using immutable catalogue definitions and game item/receipt rows.
//! Live reachability, custody locks, bay audiences and depot publication remain real static providers.
pub mod opening;
pub mod catalogue;
pub mod claims;
pub mod special;
use infinity_service::call::{notify_error, CallError};
pub fn invalid_source() -> CallError { notify_error(infinity_core::messages::crates::INVALID_SOURCE) }
