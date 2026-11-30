//! Shared game constants, server-authored player text, session data, hashes and value helpers.
//! Client mirrors and value sources are documented on each module.
//! Callers supply marshal values. This crate has no database, runtime configuration,
//! actor clock, identity authority, network transport, or game-service implementation.

pub mod binary_amount;
pub mod build_identity;
pub mod histogram;
pub mod isk;
pub mod poison;
pub mod consts;
pub mod hash;
pub mod messages;
pub mod session;
pub mod time;
pub mod vector;
