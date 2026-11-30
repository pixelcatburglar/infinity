//! Shared synchronous-lock policy: poison makes shared state untrusted.
//! Reports once and exits without recovering or dropping the damaged payload.
//! Panics outside shared locks retain their isolation. No client mirror or tables;
//! runtime-specific containment reasons are formatted by callers, not owned here.

use std::io::Write;

/// Exit classification handed to the supervising process, not a tunable.
const STATE_EXIT_CODE: i32 = 1;

/// Return a healthy lock payload, or report poison and exit without recovery.
#[track_caller]
#[inline]
pub fn lock_or_exit<T>(result: std::sync::LockResult<T>) -> T {
    match result {
        Ok(value) => value,
        // Never run Drop on damaged state before the exit.
        Err(error) => {
            std::mem::forget(error);
            poisoned(std::panic::Location::caller());
        }
    }
}

#[cold]
fn poisoned(at: &'static std::panic::Location<'static>) -> ! {
    fatal("shared lock poisoned", at, None);
}

/// Report untrusted shared state and exit. Callers release application locks first.
/// The textual reason and optional system/character identity belong to the caller.
#[cold]
pub fn fatal(reason: &str, at: &'static std::panic::Location<'static>, identity: Option<(i64, Option<i64>)>) -> ! {
    let identity = identity.map(|(system, character)| format!(" system {system} character {character:?}")).unwrap_or_default();
    {
        let mut out = std::io::stderr().lock();
        let _ = writeln!(out, "FATAL {reason} at {at}{identity} commit {} exit {STATE_EXIT_CODE}", crate::build_identity::commit());
        let _ = out.flush();
    }
    if !std::thread::panicking() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tracing::error!(target: "infinity_server::poison", location = %at, commit = crate::build_identity::commit(), exit_code = STATE_EXIT_CODE, reason, "shared state untrusted");
        }));
    }
    std::process::exit(STATE_EXIT_CODE);
}
