//! Real database and system-actor regressions for effect families.
#[cfg(feature = "tests-effects")] mod area;
#[cfg(any(feature = "tests-effects", feature = "tests-combat", feature = "tests-content", feature = "tests-ships", feature = "tests-slash", feature = "tests-social"))] pub(in crate::services) mod fixture;
#[cfg(feature = "tests-effects")] pub(in crate::services::effects) mod active_flow;
#[cfg(feature = "tests-effects")] mod heat;
#[cfg(feature = "tests-effects")] mod utilities;
#[cfg(feature = "tests-effects")] mod space;
#[cfg(feature = "tests-effects")] mod salvage;
#[cfg(feature = "tests-effects")] mod command_burst;
#[cfg(feature = "tests-effects")] mod phenomena;
#[cfg(all(feature = "tests-combat", feature = "tests-effects"))] mod source_identity;
#[cfg(feature = "tests-effects")] mod xl_launchers;
