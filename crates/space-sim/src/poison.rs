//! Runtime containment failures converted to the shared fatal-state policy.
//! The space containment proof belongs to the server, not core diagnostics.
//! No client protocol mirror or tables; this module does not recover state.

use crate::space::containment::ContainmentFailure;

/// A closed containment proof failed. Callers release every application lock
/// before calling; this reports and exits without reading another one.
#[track_caller]
#[cold]
pub(crate) fn containment_lost(reason: ContainmentFailure, system: i64, character: Option<i64>) -> ! {
    infinity_core::poison::fatal(&reason.to_string(), std::panic::Location::caller(), Some((system, character)));
}

#[cfg(all(test, feature = "tests-runtime"))]
mod tests;
