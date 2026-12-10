use super::*;

fn ball() -> Ball {
    Ball {
        id: 1, type_id: 1, owner_id: 1, corp_id: 1, alliance_id: -1, char_id: None,
        mode: MODE_STOP, radius: 1.0, signature_radius: None, mass: 1e6,
        max_vel: 100.0, agility: 1.0, speed_fraction: 1.0, pos: [0.0; 3], vel: [0.0; 3],
        old_pos: [0.0; 3], old_vel: [0.0; 3], segment_acceleration: None,
        goto: [0.0; 3], follow_id: 0, follow_range: 0.0, free: true, global: false,
        massive: true, interactive: false, warp: WarpState::default(), 
        last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim: Vec::new(),
    }
}
#[test]
fn factor_conversion_checks_rounding_and_bounds() {
    assert_eq!(Ball::warp_factor_from_speed(4.32), Some(4320));
    assert_eq!(Ball::warp_factor_from_speed(0.00049), Some(0));
    assert_eq!(Ball::warp_factor_from_speed(0.0005), Some(1));
    let boundary_speed = (i64::MAX as f64) * FACTOR_TO_AU_PER_SECOND;
    let below_boundary = f64::from_bits(boundary_speed.to_bits() - 1);
    assert_eq!(Ball::warp_factor_from_speed(below_boundary), Some(9_223_372_036_854_773_760));
    for speed in [0.0, -1.0, f64::NAN, f64::INFINITY, (i64::MAX as f64) * FACTOR_TO_AU_PER_SECOND] {
        assert_eq!(Ball::warp_factor_from_speed(speed), None);
    }
}


#[test]
fn alignment_preserves_counter_and_activates_with_range() {
    let mut b = ball();
    let target = [1_000_000.0, 0.0, 0.0];
    assert_eq!(b.warp_to(target, 1000.0, 3000), WarpOutcome::Align);
    assert_eq!(b.warp.length, -1.0);
    b.evolve_warp(0);
    assert_eq!(b.effect_stamp, -2);
    assert_eq!(b.warp_to(target, 500.0, 1), WarpOutcome::Ignored);
    assert_eq!(b.effect_stamp, -2);
    b.vel = [100.0, 0.0, 0.0];
    b.evolve_warp(1);
    assert!(b.is_warping());
    assert_eq!(b.goto, [999_000.0, 0.0, 0.0]);
    assert_eq!(b.warp.length, 999_000.0);
    assert_eq!(b.warp.min_range, 1000.0);
    assert!(!b.massive);
    b.stop();
    assert_eq!(b.warp_to([2_000_000.0, 0.0, 0.0], -1.0, 0), WarpOutcome::Align);
    assert_eq!(b.warp.length, 999_000.0);
    assert_eq!(b.warp.min_range, 0.0);
    assert_eq!(b.warp.factor, 1);
}

#[test]
fn direct_activation_uses_resolved_endpoint_once() {
    let mut b = ball();
    b.pos = [100.0, 0.0, 0.0];
    assert_eq!(b.warp_to([1_000_000.0, 0.0, 0.0], 2500.0, 4320), WarpOutcome::Align);
    assert_eq!(b.resolved_warp_endpoint(), [997_500.0, 0.0, 0.0]);
    b.activate_warp_to(11, [500_000.0, 0.0, 0.0]);
    assert_eq!(b.goto, [500_000.0, 0.0, 0.0]);
    assert_eq!(b.warp.length, 499_900.0);
    assert_eq!(b.warp.min_range, 2500.0);
    assert_eq!(b.warp.factor, 4320);
    assert_eq!(b.effect_stamp, 11);
}

#[test]
fn ignored_request_keeps_alignment_and_active_profile() {
    let mut b = ball();
    let target = [149_597_870_700.0, 0.0, 0.0];
    assert_eq!(b.warp_to(target, 0.0, 4000), WarpOutcome::Align);
    assert_eq!(b.warp_to(target, 0.0, 4320), WarpOutcome::Ignored);
    assert_eq!(b.warp.factor, 4000);
    b.vel = [100.0, 0.0, 0.0];
    b.evolve_warp(1);
    let before = b.warp_distance(b.pos, b.vel, 5.0, false);
    assert_eq!(b.warp_to(target, 0.0, 4320), WarpOutcome::Ignored);
    assert_eq!(b.warp.factor, 4000);
    assert_eq!(b.warp_distance(b.pos, b.vel, 5.0, false), before);
    b.stop();
    assert_eq!(b.warp_to(target, 0.0, 4320), WarpOutcome::Align);
    assert_eq!(b.warp.factor, 4320);
}

#[test]
fn fitted_factor_changes_long_warp_trajectory() {
    let mut slow = ball();
    let mut fast = ball();
    let target = [149_597_870_700.0, 0.0, 0.0];
    for (ship, factor) in [(&mut slow, 4000), (&mut fast, 4320)] {
        assert_eq!(ship.warp_to(target, 0.0, factor), WarpOutcome::Align);
        ship.vel = [100.0, 0.0, 0.0];
        ship.evolve_warp(1);
    }
    let slow_sample = slow.warp_distance(slow.pos, slow.vel, 5.0, false);
    let fast_sample = fast.warp_distance(fast.pos, fast.vel, 5.0, false);
    assert_ne!(slow_sample.0, fast_sample.0);
    assert_ne!(slow_sample.1, fast_sample.1);
}

#[test]
fn strict_speed_and_forced_alignment_thresholds() {
    let mut b = ball();
    b.warp_to([1_000_000.0, 0.0, 0.0], 0.0, 3000);
    b.vel = [75.0, 0.0, 0.0];
    assert!(!b.is_aligned_for_warp());
    b.vel[0] = 75.001;
    assert!(b.is_aligned_for_warp());
    b.vel = [0.0; 3];
    b.effect_stamp = -180;
    assert!(!b.is_aligned_for_warp());
    b.effect_stamp = -181;
    assert!(b.is_aligned_for_warp());
}

#[test]
fn short_and_invalid_requests_keep_native_semantics() {
    let mut b = ball();
    b.speed_fraction = 0.5;
    assert_eq!(b.warp_to([99_999.0, 0.0, 0.0], 0.0, 3000), WarpOutcome::Approach);
    assert_eq!(b.mode, MODE_GOTO);
    assert_eq!(b.speed_fraction, 0.5);
    assert_eq!(b.warp_to([f64::NAN, 0.0, 0.0], 0.0, 3000), WarpOutcome::Ignored);
    assert_eq!(b.mode, MODE_GOTO);
}

#[test]
fn in_flight_interception_preserves_cruise_motion_and_finishes_at_field() {
    let mut ship = ball();
    let origin = ship.pos;
    ship.warp.factor = 3000;
    ship.mode = MODE_WARP;
    ship.activate_warp_to(10, [100.0 * AU, 0.0, 0.0]);
    let before = ship.warp_distance(origin, [0.0; 3], 20.0, true);
    let stamp = ship.effect_stamp;
    let endpoint = [100.0 * AU - 100_000.0, 0.0, 0.0];
    let profile_before = ship.warp.profile.as_ref().unwrap().clone();
    assert!(ship.intercept_warp(endpoint, 30));
    let after = ship.warp_distance(origin, [0.0; 3], 20.0, true);
    let tolerance = 16.0 * f64::EPSILON * ship.warp.length;
    assert!(dist(before.0, after.0) < tolerance);
    assert!(dist(before.1, after.1) <= 4.0 * f64::EPSILON * len(before.1));
    assert_eq!(ship.effect_stamp, stamp);
    assert_eq!(ship.warp.factor, 3000);
    let profile = ship.warp.profile.as_ref().unwrap();
    assert_eq!(profile.speed, profile_before.speed);
    assert_eq!(profile.accel_duration, profile_before.accel_duration);
    assert_eq!(profile.decel_duration, profile_before.decel_duration);
    let end = profile.accel_duration + profile.cruise_duration + profile.decel_duration;
    let (position, _, exited) = ship.warp_distance(origin, [0.0; 3], end, false);
    assert!(dist(position, endpoint) < tolerance);
    assert!(exited);
}

#[test]
fn interception_rejects_landed_braking_and_insufficient_braking_distance() {
    let mut ship = ball();
    assert!(!ship.intercept_warp([1_000_000.0, 0.0, 0.0], 0));
    ship.warp.factor = 3000;
    ship.mode = MODE_WARP;
    ship.activate_warp_to(0, [100.0 * AU, 0.0, 0.0]);
    let original = ship.goto;
    let profile = ship.warp.profile.as_ref().unwrap();
    let braking = (profile.accel_duration + profile.cruise_duration).ceil() as i64;
    assert!(!ship.intercept_warp([original[0] - 100_000.0, 0.0, 0.0], braking));
    assert_eq!(ship.goto, original);
    assert!(!ship.intercept_warp([1000.0, 0.0, 0.0], 20));
    assert_eq!(ship.goto, original);
}
