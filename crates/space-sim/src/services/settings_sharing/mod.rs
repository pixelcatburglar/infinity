//! Real-database shared-setting transport cases; closed business lives in infinity-social.
#[cfg(all(test, feature = "tests-services"))]
#[path = "shared_settings_mgr/tests.rs"]
mod tests;
#[cfg(all(test, feature = "tests-services"))]
#[path = "overview_preset_mgr/tests.rs"]
pub(crate) mod overview_tests;
