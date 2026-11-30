//! Server-owned integration fixtures for the canonical storage DAO APIs.

#[cfg(all(test, any(
    feature = "tests-effects", feature = "tests-combat", feature = "tests-ships",
    feature = "tests-content", feature = "tests-runtime", feature = "tests-services",
    feature = "tests-inventory", feature = "tests-lua",
)))]
pub(crate) mod tests;
