//! Server-owned integration fixtures for the canonical storage DAO APIs.

#[cfg(all(test, any(feature = "tests-economy", feature = "tests-gateway", feature = "tests-inventory", feature = "tests-slash", feature = "tests-storage")))] pub(crate) mod tests;
