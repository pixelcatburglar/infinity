use super::*;

#[test]
fn unix_milliseconds_convert_to_filetime() {
    assert_eq!(filetime_from_unix_ms(0), FILETIME_UNIX_EPOCH);
    assert_eq!(filetime_from_unix_ms(1), FILETIME_UNIX_EPOCH + 10_000);
    assert_eq!(filetime_from_unix_ms(-1), FILETIME_UNIX_EPOCH - 10_000);
}

#[test]
fn signed_filetime_seconds_conversions() {
    assert_eq!(unix_seconds_from_filetime(FILETIME_UNIX_EPOCH + FILETIME_SECOND + 1), 1);
    assert_eq!(unix_seconds_from_filetime(FILETIME_UNIX_EPOCH - FILETIME_SECOND - 1), -1);
    assert_eq!(unix_seconds_from_filetime(FILETIME_UNIX_EPOCH - 1), 0);
    assert_eq!(filetime_ticks_from_seconds(2), 2 * FILETIME_SECOND);
    assert_eq!(filetime_ticks_from_seconds(-2), -2 * FILETIME_SECOND);
    assert_eq!(filetime_ticks_from_seconds(0), 0);
}

#[test]
fn filetime_to_unix_nanoseconds_preserves_ticks_and_checks_overflow() {
    assert_eq!(unix_ns_from_filetime(FILETIME_UNIX_EPOCH), Some(0));
    assert_eq!(unix_ns_from_filetime(FILETIME_UNIX_EPOCH + 1), Some(100));
    assert_eq!(unix_ns_from_filetime(FILETIME_UNIX_EPOCH - 1), Some(-100));
    assert_eq!(unix_ns_from_filetime(crate::consts::FAR_FUTURE), Some(4_132_224_000_000_000_000));
    assert_eq!(unix_ns_from_filetime(i64::MIN), None);
    assert_eq!(unix_ns_from_filetime(i64::MAX), None);
}

#[test]
fn filetime_to_unix_parts_normalizes_and_preserves_ticks() {
    let cases = [
        (FILETIME_UNIX_EPOCH, (0, 0)),
        (FILETIME_UNIX_EPOCH + 1, (0, 100)),
        (FILETIME_UNIX_EPOCH - 1, (-1, 999_999_900)),
        (FILETIME_UNIX_EPOCH + FILETIME_SECOND - 1, (0, 999_999_900)),
        (FILETIME_UNIX_EPOCH + FILETIME_SECOND + 1_234_567, (1, 123_456_700)),
        (0, (-11_644_473_600, 0)),
    ];
    for (ticks, expected) in cases {
        assert_eq!(unix_parts_from_filetime(ticks), expected);
    }

    for ticks in cases.map(|(ticks, _)| ticks).into_iter().chain([i64::MIN, i64::MAX]) {
        let (seconds, nanos) = unix_parts_from_filetime(ticks);
        assert!((0..1_000_000_000).contains(&nanos));
        assert_eq!(nanos % FILETIME_TICK_NS as i32, 0);
        assert_eq!(
            i128::from(seconds) * i128::from(FILETIME_SECOND)
                + i128::from(nanos) / i128::from(FILETIME_TICK_NS),
            i128::from(ticks) - i128::from(FILETIME_UNIX_EPOCH)
        );
    }
}

#[test]
fn filetime_timestamp_milliseconds_round_up() {
    assert_eq!(unix_ms_from_filetime_ceil(FILETIME_UNIX_EPOCH), 0);
    assert_eq!(unix_ms_from_filetime_ceil(FILETIME_UNIX_EPOCH + FILETIME_TICKS_PER_MS), 1);
    assert_eq!(unix_ms_from_filetime_ceil(FILETIME_UNIX_EPOCH + FILETIME_TICKS_PER_MS + 1), 2);
    assert_eq!(unix_ms_from_filetime_ceil(FILETIME_UNIX_EPOCH - FILETIME_TICKS_PER_MS), -1);
    assert_eq!(unix_ms_from_filetime_ceil(FILETIME_UNIX_EPOCH - FILETIME_TICKS_PER_MS + 1), 0);
}

#[test]
fn dogma_days_convert_to_whole_second_filetime() {
    assert_eq!(filetime_from_dogma_days(0.0), Some(FILETIME_UNIX_EPOCH));
    assert_eq!(filetime_from_dogma_days(0.5), Some(FILETIME_UNIX_EPOCH + FILETIME_DAY / 2));
    let seconds_per_day = FILETIME_DAY as f64 / FILETIME_SECOND as f64;
    assert_eq!(filetime_from_dogma_days(0.49 / seconds_per_day), Some(FILETIME_UNIX_EPOCH));
    assert_eq!(filetime_from_dogma_days(0.51 / seconds_per_day), Some(FILETIME_UNIX_EPOCH + FILETIME_SECOND));
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, -f64::MAX] {
        assert_eq!(filetime_from_dogma_days(value), None);
    }
    assert_eq!(filetime_from_dogma_days(i64::MAX as f64 / FILETIME_DAY as f64), None);
}

#[test]
fn hours_convert_to_checked_filetime_ticks() {
    assert_eq!(filetime_ticks_from_hours(0.0), Some(0));
    assert_eq!(filetime_ticks_from_hours(1.5), Some(FILETIME_HOUR + FILETIME_HOUR / 2));
    assert_eq!(filetime_ticks_from_hours(-1.0), Some(-FILETIME_HOUR));
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, -f64::MAX] {
        assert_eq!(filetime_ticks_from_hours(value), None);
    }
    assert_eq!(filetime_ticks_from_hours(i64::MAX as f64 / FILETIME_HOUR as f64), None);
}
