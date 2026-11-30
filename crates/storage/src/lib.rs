//! PostgreSQL execution, diagnostics and plain game/static-data persistence.
//! Callers own connection pools, managed transactions and runtime effects.

mod error;
mod executor;
pub mod jobs;
pub mod timing;
pub mod transaction;
pub mod dao;

pub use error::Error;
pub use executor::{Executor, Uncached};
