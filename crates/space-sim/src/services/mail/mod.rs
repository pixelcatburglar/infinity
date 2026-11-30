//! World-backed communication capabilities and real database integration cases.
//! Mail business, wire projection and mailing-list authority live in infinity-social.
mod runtime;
#[cfg(all(test, feature = "tests-social"))]
#[path = "delivery/tests.rs"]
mod delivery_tests;
#[cfg(all(test, feature = "tests-social"))]
mod tests;
