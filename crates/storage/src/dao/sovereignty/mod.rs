//! Typed sovereignty persistence; client behavior and transactions belong to callers.
//! Uses the game sovereignty tables and authored Lua package versions.
//! Development-index points in game.sov_development* are independent of Hub or
//! owner rows, so losing a Hub or a claim never removes index state.

pub mod systems;
pub mod structures;
pub mod capture;
pub mod policy;
pub mod history;
pub mod sources;
pub mod windows;
pub mod campaigns;
pub mod nodes;
pub mod workforce;

