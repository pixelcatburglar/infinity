//! Economic business operations over shared storage and service contracts.
//! Mirrors the market, wallet, contract, insurance, billing, store and industry
//! client services using durable game data and immutable SDE inputs. Transport,
//! live inventory custody, scheduling and actor publication stay with runtime
//! adapters; this crate does not own a connection pool or transaction runner.

pub mod account;
pub mod bills;
pub mod bounty;
pub mod contracts;
pub mod corpwallet;
pub mod crates;
pub mod industry;
pub mod insurance;
pub mod market;
pub mod plex_vault;
pub mod repair;
pub mod store;
pub mod wallets;

#[cfg(test)]
mod tests;
