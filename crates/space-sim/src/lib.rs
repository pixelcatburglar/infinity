//! Cohesive gameplay runtime, actors, persistence orchestration and client protocols.
//! Mirrors the client's services, machoNet handshake, gateway and chat protocols.
//! Uses the game database, immutable SDE and authored Lua/content resources.
//! Listener binding, admission state, process signals and image/CDN hosting stay
//! in the server executable; this library does not own process startup or teardown.

pub mod chat;
pub mod client;
mod dao;
pub mod db;
pub mod gateway;
pub mod handshake;
pub mod live_sessions;
pub mod lua;
mod npc_security;
mod poison;
pub mod progress;
pub mod runtime_watchdog;
pub mod scheduler;
pub mod sde;
pub mod services;
pub mod shutdown;
pub mod space;

#[cfg(test)]
mod tests;
