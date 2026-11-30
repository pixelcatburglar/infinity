//! Host-only process and connection boundary regressions.
//! Runtime fixtures and actor helpers live in the runtime crate's private tests.

#[cfg(not(feature = "tests-runtime"))]
compile_error!("No host test domain selected; enable tests-runtime. Gameplay tests belong to infinity-space-sim.");

#[cfg(feature = "tests-runtime")]
mod handshake;
#[cfg(feature = "tests-runtime")]
mod startup;
