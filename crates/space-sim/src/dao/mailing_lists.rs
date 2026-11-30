//! Server-owned integration fixtures for the canonical storage DAO APIs.

#[cfg(all(test, any(feature = "tests-social", feature = "tests-storage")))]
pub(crate) mod tests;
