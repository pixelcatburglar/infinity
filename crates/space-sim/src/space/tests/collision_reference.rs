//! Native collision trajectory/wire replay, except the documented server-policy
//! overlap ceiling. Original native fixtures remain unchanged as historical evidence.
//! Fixtures exercise existing System APIs without a native runtime or database.

use super::*;
use super::destiny_reference::{launch_native, replay, replay_fractions, ship, STREAM_TICKS};

fn setup(name: &str) -> Vec<Ball> {
    match name {
        "station-sphere-deep-overlap" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                mass: 1e+34,
                radius: 33413.0,
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(60000004, [1723680890880.0, 256414064640.0, -60755435520.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                mass: 1480000.0,
                radius: 27.0,
                max_vel: 370.0,
                agility: 4.1,
                speed_fraction: 0.0,
                ..ship(1, [1723680887592.2163, 256414064640.0, -60755442260.955345], [-162.19732431195877, 0.0, -332.55379713069175])
            });
            balls
        }
        "dynamic-equal-head-on" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                max_vel: 100.0,
                ..ship(1, [-50.0, 0.0, 0.0], [100.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                ..ship(2, [50.0, 0.0, 0.0], [-100.0, 0.0, 0.0])
            });
            balls
        }
        "dynamic-unequal-head-on" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                max_vel: 100.0,
                ..ship(1, [-50.0, 0.0, 0.0], [100.0, 0.0, 0.0])
            });
            balls.push(Ball {
                mass: 4000000.0,
                max_vel: 100.0,
                agility: 0.25,
                ..ship(2, [50.0, 0.0, 0.0], [-100.0, 0.0, 0.0])
            });
            balls
        }
        "stationary-contact-boundaries" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                max_vel: 100.0,
                speed_fraction: 0.0,
                ..ship(1, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                speed_fraction: 0.0,
                ..ship(2, [20.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                speed_fraction: 0.0,
                ..ship(3, [0.0, 100000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(4, [15.0, 100000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                speed_fraction: 0.0,
                ..ship(5, [0.0, 200000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                massive: false,
                interactive: false,
                ..ship(6, [15.0, 200000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                speed_fraction: 0.0,
                ..ship(7, [0.0, 300000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(8, [15.0, 300000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                speed_fraction: 0.0,
                cloak: 1,
                ..ship(9, [0.0, 400000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(10, [15.0, 400000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                speed_fraction: 0.0,
                ..ship(11, [0.0, 500000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                speed_fraction: 0.0,
                cloak: 1,
                ..ship(12, [15.0, 500000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls
        }
        "fixed-fast-crossing" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                max_vel: 400.0,
                ..ship(1, [-100.0, 0.0, 0.0], [400.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(2, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 400.0,
                ..ship(3, [-100.0, 100000.0, 0.0], [400.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(4, [0.0, 100020.1, 0.0], [0.0, 0.0, 0.0])
            });
            balls
        }
        "coincident-overlap-mass-ratio" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                max_vel: 100.0,
                ..ship(1, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                mass: 30000000.0,
                max_vel: 100.0,
                ..ship(2, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls
        }
        "multiple-fixed-obstacles" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                max_vel: 100.0,
                ..ship(1, [-50.0, 0.0, 0.0], [100.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(2, [0.0, 12.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(3, [15.0, -12.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                ..ship(4, [-50.0, 100000.0, 0.0], [100.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(5, [0.0, 100000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(6, [-8.0, 100016.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls
        }
        "collision-filter-lanes" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                max_vel: 100.0,
                ..ship(1, [-50.0, 0.0, 0.0], [100.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                massive: false,
                interactive: false,
                ..ship(2, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 100.0,
                ..ship(3, [-50.0, 100000.0, 0.0], [100.0, 0.0, 0.0])
            });
            balls.push(Ball {
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(4, [0.0, 100000.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls
        }
        "warp-through-obstacle" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                ..ship(1, [0.0, 0.0, 0.0], [200.0, 0.0, 0.0])
            });
            balls.push(Ball {
                radius: 1000.0,
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                interactive: false,
                ..ship(2, [1000000.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls
        }
        "missile-owner-target" => {
            let mut balls = Vec::new();
            balls.push(Ball {
                radius: 30.0,
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                ..ship(1, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                radius: 1.0,
                max_vel: 1500.0,
                massive: false,
                interactive: false,
                ..ship(2, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls.push(Ball {
                radius: 30.0,
                max_vel: 0.0,
                speed_fraction: 0.0,
                mode: MODE_RIGID,
                free: false,
                global: true,
                ..ship(3, [10000.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            });
            balls
        }
        _ => panic!("unknown collision scenario {name}"),
    }
}

fn commands(system: &mut System, name: &str) {
    match name {
        "station-sphere-deep-overlap" => {
        }
        "dynamic-equal-head-on" => {
            system.command(1, |b, _, _| { b.goto_direction([1.0, 0.0, 0.0]); vec![] });
            system.command(2, |b, _, _| { b.goto_direction([-1.0, 0.0, 0.0]); vec![] });
        }
        "dynamic-unequal-head-on" => {
            system.command(1, |b, _, _| { b.goto_direction([1.0, 0.0, 0.0]); vec![] });
            system.command(2, |b, _, _| { b.goto_direction([-1.0, 0.0, 0.0]); vec![] });
        }
        "stationary-contact-boundaries" => {
            system.command(8, |b, _, _| { b.cloak = 1; b.massive = false; vec![] });
        }
        "fixed-fast-crossing" => {
            system.command(1, |b, _, _| { b.goto_direction([1.0, 0.0, 0.0]); vec![] });
            system.command(3, |b, _, _| { b.goto_direction([1.0, 0.0, 0.0]); vec![] });
        }
        "coincident-overlap-mass-ratio" => {
        }
        "multiple-fixed-obstacles" => {
            system.command(1, |b, _, _| { b.goto_direction([1.0, 0.0, 0.0]); vec![] });
            system.command(4, |b, _, _| { b.goto_direction([1.0, 0.0, 0.0]); vec![] });
        }
        "collision-filter-lanes" => {
            system.command(4, |b, _, _| { b.cloak = 1; b.massive = false; vec![] });
            system.command(1, |b, _, _| { b.goto_direction([1.0, 0.0, 0.0]); vec![] });
            system.command(3, |b, _, _| { b.goto_direction([1.0, 0.0, 0.0]); vec![] });
        }
        "warp-through-obstacle" => {
            system.command(1, |b, _, _| { b.warp_to([149597870700.0, 0.0, 0.0], 20000.0, 3000); vec![] });
        }
        "missile-owner-target" => {
            let missile = system.ball(2).unwrap().clone();
            launch_native(system, missile, 3, 1);
        }
        _ => panic!("unknown collision scenario {name}"),
    }
}

// Server policy: 85 m/s² effective overlap ceiling; see docs/limitations.md.
// The ship deliberately differs from the historical unbounded native impulse.
fn bounded_overlap_replay(mut inspect: impl FnMut(i64, &Ball, &Ball, &Ball)) {
    crate::tests::init_config();
    let balls = setup("station-sphere-deep-overlap");
    let initial_station = balls[0].clone();
    let initial_ship = balls[1].clone();
    let mut system = System::default();
    for ball in balls { system.insert(ball); }
    assert_eq!(system.ball(1).unwrap().pos, initial_ship.pos);
    assert_eq!(system.ball(1).unwrap().vel, initial_ship.vel);
    for tick in 0..=120 {
        let previous = system.ball(1).unwrap().clone();
        if tick > 0 { system.tick(tick * 1000); }
        let ball = system.ball(1).unwrap();
        let station = system.ball(60000004).unwrap();
        assert_eq!(station.mode, MODE_RIGID);
        assert_eq!((station.pos, station.vel), (initial_station.pos, initial_station.vel));
        assert_eq!(ball.mode, MODE_STOP);
        assert!(ball.pos.iter().chain(ball.vel.iter()).all(|value| value.is_finite()));
        inspect(tick, &previous, ball, station);
    }
}

fn native_overlap_rows() -> std::collections::BTreeMap<(i64, i64), serde_json::Value> {
    super::destiny_reference::fixture("station-sphere-deep-overlap",
        include_str!("fixtures/station-sphere-deep-overlap.jsonl"),
        &std::collections::BTreeSet::from([1, 60000004]), &STREAM_TICKS)
}

#[test]
fn station_sphere_deep_overlap_bounded_trajectory() {
    let native = native_overlap_rows();
    let mut escaped = false;
    bounded_overlap_replay(|tick, previous, ball, station| {
        if tick == 0 { return; }
        let acceleration = ball.segment_acceleration.unwrap();
        let mass = ball.mass * f64::from(ball.agility);
        let factor = integration_factor(mass, DESTINY_FRICTION);
        assert_eq!((ball.pos, ball.vel), integrate(previous.pos, previous.vel,
            acceleration, mass, DESTINY_FRICTION, factor, 1.0));
        let radial = sub(previous.pos, station.pos);
        let before = len(radial);
        let distance = len(sub(ball.pos, station.pos));
        let radius = f64::from(ball.radius) + f64::from(station.radius);
        if before <= radius {
            assert!(distance > before, "tick {tick}: separation must increase");
            let magnitude = len(acceleration);
            assert!(magnitude > 0.0 && magnitude <= 85.0 + 1e-9);
            // The native response also brakes outward momentum near separation.
            assert!(dot(acceleration, radial) > 0.0
                || (dot(previous.vel, radial) > 0.0 && len(ball.vel) < len(previous.vel)),
                "tick {tick}: response must separate or brake outward motion");
        } else {
            assert_eq!(acceleration, [0.0; 3], "no impulse after separation");
        }
        escaped |= distance > radius;
        if tick == 1 {
            let legacy: infinity_core::vector::V3 =
                std::array::from_fn(|axis| native[&(1, 1)]["vel"][axis].as_f64().unwrap());
            assert!(len(ball.vel) < 1000.0 && len(ball.vel) < len(legacy) / 10.0);
        }
    });
    assert!(escaped, "the bounded response must leave the station within 120 ticks");
}

#[test]
fn station_sphere_deep_overlap_bounded_stream() {
    let native = native_overlap_rows();
    bounded_overlap_replay(|tick, _, ball, station| {
        if !STREAM_TICKS.contains(&tick) { return; }
        assert_eq!(super::destiny_reference::stream_hex(station),
            native[&(tick, station.id)]["stream"].as_str().unwrap());
        let mut bytes = Vec::new();
        ball.write(&mut bytes, true);
        // Decode the fixed STOP/free-ball layout independently of the writer.
        assert_eq!(bytes.len(), 100);
        assert_eq!(&bytes[0..8], &ball.id.to_le_bytes());
        assert_eq!(bytes[8], ball.mode);
        assert_eq!(&bytes[9..13], &ball.radius.to_le_bytes());
        for axis in 0..3 {
            assert_eq!(&bytes[13 + axis * 8..21 + axis * 8], &ball.pos[axis].to_le_bytes());
            assert_eq!(&bytes[67 + axis * 8..75 + axis * 8], &ball.vel[axis].to_le_bytes());
        }
        assert!(ball.free && ball.massive && ball.interactive && !ball.global);
        assert_eq!(bytes[37], FLAG_FREE | FLAG_MASSIVE | FLAG_INTERACTIVE);
        assert_eq!(&bytes[38..46], &ball.mass.to_le_bytes());
        assert_eq!(bytes[46], ball.cloak);
        assert_eq!(&bytes[47..55], &(-1i64).to_le_bytes());
        assert_eq!(&bytes[55..59], &(ball.corp_id as i32).to_le_bytes());
        assert_eq!(&bytes[59..63], &(ball.alliance_id as i32).to_le_bytes());
        assert_eq!(&bytes[63..67], &ball.max_vel.to_le_bytes());
        assert_eq!(&bytes[91..95], &ball.agility.to_le_bytes());
        assert_eq!(&bytes[95..99], &ball.speed_fraction.to_le_bytes());
        assert_eq!(bytes[99], 0xff);
    });
}

#[test]
fn station_sphere_deep_overlap_bounded_fractions() {
    // The retained native fraction fixture describes the deliberately uncapped
    // trajectory; bounded interpolation is checked against its actual segment.
    bounded_overlap_replay(|tick, previous, ball, _| {
        if tick == 0 { return; }
        assert_eq!((ball.old_pos, ball.old_vel), (previous.pos, previous.vel));
        let mass = ball.mass * f64::from(ball.agility);
        let factor = integration_factor(mass, DESTINY_FRICTION);
        for (fraction, offset) in [(0.0, 0), (0.1, 100), (0.5, 500), (0.9, 900), (1.0, 1000)] {
            let actual = ball.state_at(tick * 1000 + offset);
            assert!(actual.0.iter().chain(actual.1.iter()).all(|value| value.is_finite()));
            assert_eq!(actual, integrate(ball.old_pos, ball.old_vel,
                ball.segment_acceleration.unwrap_or_default(), mass, DESTINY_FRICTION, factor, fraction));
            if offset == 0 { assert_eq!(actual, (previous.pos, previous.vel)); }
            if offset == 1000 { assert_eq!(actual, (ball.pos, ball.vel)); }
        }
    });
}

macro_rules! scenario_tests {
    ($trajectory:ident, $stream:ident, $name:literal, $fixture:literal) => {
        #[test] fn $trajectory() { replay($name, include_str!($fixture), setup($name), &STREAM_TICKS, false, |s| commands(s, $name)); }
        #[test] fn $stream() { replay($name, include_str!($fixture), setup($name), &STREAM_TICKS, true, |s| commands(s, $name)); }
    };
}
scenario_tests!(dynamic_equal_head_on_trajectory, dynamic_equal_head_on_stream, "dynamic-equal-head-on", "fixtures/dynamic-equal-head-on.jsonl");
scenario_tests!(dynamic_unequal_head_on_trajectory, dynamic_unequal_head_on_stream, "dynamic-unequal-head-on", "fixtures/dynamic-unequal-head-on.jsonl");
scenario_tests!(stationary_contact_boundaries_trajectory, stationary_contact_boundaries_stream, "stationary-contact-boundaries", "fixtures/stationary-contact-boundaries.jsonl");
scenario_tests!(fixed_fast_crossing_trajectory, fixed_fast_crossing_stream, "fixed-fast-crossing", "fixtures/fixed-fast-crossing.jsonl");
scenario_tests!(coincident_overlap_mass_ratio_trajectory, coincident_overlap_mass_ratio_stream, "coincident-overlap-mass-ratio", "fixtures/coincident-overlap-mass-ratio.jsonl");
scenario_tests!(multiple_fixed_obstacles_trajectory, multiple_fixed_obstacles_stream, "multiple-fixed-obstacles", "fixtures/multiple-fixed-obstacles.jsonl");
scenario_tests!(collision_filter_lanes_trajectory, collision_filter_lanes_stream, "collision-filter-lanes", "fixtures/collision-filter-lanes.jsonl");
scenario_tests!(warp_through_obstacle_trajectory, warp_through_obstacle_stream, "warp-through-obstacle", "fixtures/warp-through-obstacle.jsonl");
scenario_tests!(missile_owner_target_trajectory, missile_owner_target_stream, "missile-owner-target", "fixtures/missile-owner-target.jsonl");

macro_rules! fraction_test {
    ($test:ident, $name:literal, $fixture:literal) => {
        #[test] fn $test() { replay_fractions($name, include_str!($fixture), setup($name), |s| commands(s, $name)); }
    };
}
fraction_test!(dynamic_unequal_head_on_fractions, "dynamic-unequal-head-on", "fixtures/dynamic-unequal-head-on-fractions.jsonl");
fraction_test!(stationary_contact_boundaries_fractions, "stationary-contact-boundaries", "fixtures/stationary-contact-boundaries-fractions.jsonl");
fraction_test!(fixed_fast_crossing_fractions, "fixed-fast-crossing", "fixtures/fixed-fast-crossing-fractions.jsonl");
fraction_test!(multiple_fixed_obstacles_fractions, "multiple-fixed-obstacles", "fixtures/multiple-fixed-obstacles-fractions.jsonl");

#[test] fn coincident_overlap_mass_ratio_reversed_trajectory() {
    let name = "coincident-overlap-mass-ratio";
    let mut balls = setup(name);
    balls.reverse();
    replay(name, include_str!("fixtures/coincident-overlap-mass-ratio.jsonl"), balls, &STREAM_TICKS, false, |s| commands(s, name));
}

#[test] fn coincident_overlap_mass_ratio_reversed_stream() {
    let name = "coincident-overlap-mass-ratio";
    let mut balls = setup(name);
    balls.reverse();
    replay(name, include_str!("fixtures/coincident-overlap-mass-ratio.jsonl"), balls, &STREAM_TICKS, true, |s| commands(s, name));
}

#[test] fn multiple_fixed_obstacles_reversed_trajectory() {
    let name = "multiple-fixed-obstacles";
    let mut balls = setup(name);
    balls.reverse();
    replay(name, include_str!("fixtures/multiple-fixed-obstacles.jsonl"), balls, &STREAM_TICKS, false, |s| commands(s, name));
}

#[test] fn multiple_fixed_obstacles_reversed_stream() {
    let name = "multiple-fixed-obstacles";
    let mut balls = setup(name);
    balls.reverse();
    replay(name, include_str!("fixtures/multiple-fixed-obstacles.jsonl"), balls, &STREAM_TICKS, true, |s| commands(s, name));
}
