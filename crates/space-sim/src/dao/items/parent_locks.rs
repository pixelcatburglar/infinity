//! Server-owned integration fixtures for the canonical storage DAO APIs.

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-economy", feature = "tests-effects", feature = "tests-inventory", feature = "tests-lua", feature = "tests-ships", feature = "tests-storage", feature = "tests-content")))] pub(crate) mod tests;
