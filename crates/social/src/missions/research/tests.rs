use super::*;

#[test]
fn research_admission_checks_level_one_and_corporation_floor() {
    assert!(!allowed(1, [-1.5, -1.5, -1.5]));
    assert!(allowed(1, [-1.5, -1.5, -1.0]));
    assert!(!allowed(1, [-2.0, 0.0, 0.0]));
    assert!(!allowed(4, [8.0, 2.99, 8.0]));
    assert!(allowed(4, [5.0, 3.0, 0.0]));
    assert!(!allowed(4, [4.99, 3.0, 0.0]));
}

#[test]
fn stored_rate_accrues_until_observation_then_new_rate_applies() {
    let start = FILETIME_DAY;
    let mut row = dao::Research { agent_id: 1, skill_type_id: 1, started_at: start,
        updated_at: start, accrued_points: 7.0, points_per_day: rate(4, 4, [5.0, 3.0, 0.0]) };
    assert_eq!(row.points_per_day, 67.2);
    assert_eq!(points(&row, start - 1), 7.0);
    let observed = start + FILETIME_DAY;
    let banked = points(&row, observed);
    assert_eq!(banked, 74.2);
    row.accrued_points = banked;
    row.updated_at = observed;
    row.points_per_day = rate(4, 5, [5.0, 3.0, 0.0]);
    assert_eq!(points(&row, observed), banked);
    assert!((points(&row, observed + FILETIME_DAY) - (banked + 85.05)).abs() < 1e-10);
}
