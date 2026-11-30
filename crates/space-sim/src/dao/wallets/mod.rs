//! Server-owned integration fixtures for the canonical storage DAO APIs.

pub(crate) mod accounts;
#[cfg(all(test, feature = "tests-storage"))]
mod tests;
pub(crate) mod journal;
pub(crate) mod loyalty;
