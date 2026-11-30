//! Contract custody runtime regressions use the production static inventory adapter.
#[cfg(all(test, feature = "tests-economy"))]
#[path = "custody/tests.rs"]
mod tests;
