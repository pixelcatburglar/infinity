//! Shared wall-clock readings, FILETIME timestamps and time-unit conversions.
//! Mirrors `blue.os.GetWallclockTime()` and `dogma/attributes/datetime.py`.
//! Uses the system wall clock and shared client constants; no database or configuration.
//! Actor simulation clocks, Destiny stamps and gameplay timing formulas are not owned here.

use crate::consts::{FILETIME_DAY, FILETIME_HOUR, FILETIME_SECOND, FILETIME_UNIX_EPOCH, SECONDS_PER_MINUTE};

/// Windows FILETIME uses 100 ns ticks, hence 10,000 ticks per millisecond.
const FILETIME_TICKS_PER_MS: i64 = 10_000;
/// Windows FILETIME tick duration in nanoseconds.
const FILETIME_TICK_NS: u32 = 100;
/// SI time conversion.
pub const MILLISECONDS_PER_SECOND: i64 = 1000;

/// Convert a millisecond duration to FILETIME ticks.
pub fn filetime_ticks_from_ms(ms: f64) -> i64 {
    (ms * FILETIME_TICKS_PER_MS as f64) as i64
}

/// Convert a signed FILETIME duration to whole milliseconds, truncating toward zero.
pub fn ms_from_filetime_ticks(ticks: i64) -> i64 {
    ticks / FILETIME_TICKS_PER_MS
}
/// Convert a FILETIME timestamp to Unix seconds, truncating toward zero.
pub fn unix_seconds_from_filetime(ticks: i64) -> i64 {
    ((i128::from(ticks) - i128::from(FILETIME_UNIX_EPOCH)) / i128::from(FILETIME_SECOND)) as i64
}

/// Convert FILETIME to Unix seconds and nanoseconds using standard protobuf Timestamp normalization.
pub fn unix_parts_from_filetime(ticks: i64) -> (i64, i32) {
    let delta = i128::from(ticks) - i128::from(FILETIME_UNIX_EPOCH);
    let second = i128::from(FILETIME_SECOND);
    // The full i64 FILETIME domain fits in i64 seconds and the subsecond remainder fits in i32 nanoseconds.
    (delta.div_euclid(second) as i64, (delta.rem_euclid(second) * i128::from(FILETIME_TICK_NS)) as i32)
}

/// Convert a FILETIME timestamp to checked Unix nanoseconds without losing ticks.
pub fn unix_ns_from_filetime(ticks: i64) -> Option<i64> {
    i64::try_from((i128::from(ticks) - i128::from(FILETIME_UNIX_EPOCH)) * i128::from(FILETIME_TICK_NS)).ok()
}

/// Convert a signed whole-second duration to FILETIME ticks.
pub fn filetime_ticks_from_seconds(seconds: i64) -> i64 {
    seconds * FILETIME_SECOND
}

/// Start of `at`'s client day in FILETIME ticks, truncating toward zero.
pub fn filetime_day_start(at: i64) -> i64 {
    at / FILETIME_DAY * FILETIME_DAY
}

/// Add whole seconds, saturating the tick duration before the deadline.
pub fn filetime_deadline_from_seconds_saturating(now: i64, seconds: i64) -> i64 {
    now.saturating_add(seconds.saturating_mul(FILETIME_SECOND))
}
/// Convert the SDE datetime unit (days since Unix epoch) as
/// `dogma/attributes/datetime.py::float_as_time`, rounded to whole seconds.
pub fn filetime_from_dogma_days(days: f64) -> Option<i64> {
    let seconds = ((days * FILETIME_DAY as f64 + FILETIME_UNIX_EPOCH as f64) / FILETIME_SECOND as f64).round();
    if !seconds.is_finite() || seconds < i64::MIN as f64 || seconds >= i64::MAX as f64 { return None; }
    i64::try_from((seconds as i128) * i128::from(FILETIME_SECOND)).ok()
}

/// Convert a finite hour duration to FILETIME ticks, rejecting overflow.
pub fn filetime_ticks_from_hours(hours: f64) -> Option<i64> {
    let ticks = hours * FILETIME_HOUR as f64;
    if !ticks.is_finite() || ticks < i64::MIN as f64 || ticks >= i64::MAX as f64 { return None; }
    Some(ticks as i64)
}

/// Convert a FILETIME timestamp to Unix milliseconds, rounding toward positive infinity.
pub fn unix_ms_from_filetime_ceil(ticks: i64) -> i64 {
    let delta = i128::from(ticks) - i128::from(FILETIME_UNIX_EPOCH);
    let divisor = i128::from(FILETIME_TICKS_PER_MS);
    (delta.div_euclid(divisor) + i128::from(delta.rem_euclid(divisor) != 0)) as i64
}


/// Convert Unix milliseconds to Windows FILETIME without losing integer precision.
pub fn filetime_from_unix_ms(ms: i64) -> i64 {
    FILETIME_UNIX_EPOCH + ms * FILETIME_TICKS_PER_MS
}

/// Windows FILETIME (100ns since 1601), the unit of `blue.os.GetWallclockTime()`.
pub fn filetime_now() -> i64 {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    FILETIME_UNIX_EPOCH + (unix.as_nanos() / u128::from(FILETIME_TICK_NS)) as i64
}

/// Convert milliseconds to seconds.
pub fn ms_to_seconds(ms: f64) -> f64 { ms / MILLISECONDS_PER_SECOND as f64 }
/// Convert minutes to seconds without discarding fractional minutes.
pub fn minutes_to_seconds(minutes: f64) -> f64 { minutes * SECONDS_PER_MINUTE as f64 }
/// Convert seconds to milliseconds without discarding fractions.
pub fn seconds_to_ms_f64(seconds: f64) -> f64 { seconds * MILLISECONDS_PER_SECOND as f64 }
/// Convert seconds to whole milliseconds.
pub fn seconds_to_ms(seconds: f64) -> u64 { seconds_to_ms_f64(seconds) as u64 }

/// Wall clock in Unix milliseconds (not a Destiny event stamp).
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}
/// Strictly next wall-clock boundary for a positive interval in milliseconds.
pub fn next_aligned_ms(unix_ms: i64, interval_ms: i64) -> i64 {
    unix_ms.saturating_add(interval_ms - unix_ms.rem_euclid(interval_ms))
}

#[cfg(test)] mod tests;
