//! Server-owned integration fixtures for the canonical storage DAO APIs.

pub(crate) mod development;
#[cfg(all(test, feature = "tests-storage"))]
mod tests;
