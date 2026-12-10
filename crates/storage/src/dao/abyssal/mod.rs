//! Ordinary Abyss persistence for `abyss/client/abyssal_service.py`.
//! Owns only game.abyssal_* identities, sampled plans and irreversible facts.
//! Call every mutator inside the existing db.transaction, together with the
//! inventory, transfer or accepted-loss owner. No combat state or static content
//! definitions are stored here; no transaction runner or actor is implemented.

pub mod runs;
pub mod members;
pub mod rooms;
pub mod objects;
pub mod leases;
pub mod types;
