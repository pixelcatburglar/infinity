//! Combat drone pursuit using native Orbit and speed-fraction actions.
//! Clients consume Orbit/SetSpeedFraction; regimes use effective server dogma.
//! Regime changes use actor ball state, not a second movement cache or database.
//! Mining, salvage and return/contact steering are not handled here.
use super::*;

/// Server pursuit policy: release fast propulsion after half a chase distance
/// or one orbit radius of inward travel, whichever gives the wider dead band.
const CHASE_DEAD_BAND_FRACTION: f64 = 0.5;

fn pursuit(ball: &Ball, target: &Ball, spec: &DroneSpec, ms: i64) -> (f32, f32) {
    let orbit = spec.orbit_range.max(0.0);
    let range = if spec.optimal_range > 0.0 { orbit.min(spec.optimal_range) } else { orbit }.min(f32::MAX as f64) as f32;
    let cruise = spec.cruise_speed.max(0.0);
    let fraction = if ball.max_vel > 0.0 { (cruise / f64::from(ball.max_vel)).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let separation = sub(target.position_at(ms), ball.position_at(ms));
    let distance = len(separation);
    let gap = (distance - f64::from(ball.radius) - f64::from(target.radius)).max(0.0);
    let latched = ball.mode == MODE_ORBIT && ball.follow_id == target.id && ball.speed_fraction == 1.0;
    let dead_band = spec.chase_distance.min(f64::from(range).max(spec.chase_distance * CHASE_DEAD_BAND_FRACTION));
    let threshold = if latched { spec.chase_distance - dead_band } else { spec.chase_distance };
    let closing = if distance > 0.0 { let relative = sub(ball.vel, target.vel); relative.iter().zip(separation).map(|(v, d)| v * d).sum::<f64>() / distance } else { 0.0 };
    let arrived = latched && gap <= spec.chase_distance && closing <= cruise;
    // Never release to a speed at which the target immediately pulls away.
    let fast = len(target.vel) > cruise || (spec.chase_distance > 0.0 && !arrived && gap > threshold);
    (range, if fast { 1.0 } else { fraction })
}

impl System {
    pub(super) fn drone_pursuit(&mut self, id: i64, target: i64) {
        let Some(brain) = self.drones.get(&id) else { return };
        let generation = brain.record.order_generation;
        let Some((ball, victim)) = self.ball(id).zip(self.ball(target)) else { return };
        let (range, fraction) = pursuit(ball, victim, &brain.record.spec, self.ms);
        if ball.mode == MODE_ORBIT && ball.follow_id == target && ball.follow_range == range && ball.speed_fraction == fraction { return; }
        self.command(id, move |ball, stamp, s| {
            let Some(brain) = s.drones.get(&id).filter(|b| b.record.order_generation == generation && b.record.target == Some(target)) else { return Vec::new() };
            let Some(victim) = s.ball(target) else { return Vec::new() };
            let (range, fraction) = pursuit(ball, victim, &brain.record.spec, s.now_ms());
            let orbit_changed = ball.mode != MODE_ORBIT || ball.follow_id != target || ball.follow_range != range;
            let speed_changed = ball.speed_fraction != fraction;
            if !orbit_changed && !speed_changed { return Vec::new(); }
            if orbit_changed && !ball.orbit(victim, range) { return Vec::new(); }
            ball.set_speed_fraction(fraction);
            let mut events = Vec::with_capacity(2);
            if orbit_changed { events.push(event(stamp, "Orbit", vec![Value::Int(id), Value::Int(target), Value::Float(f64::from(range))])); }
            if orbit_changed || speed_changed { events.push(event(stamp, "SetSpeedFraction", vec![Value::Int(id), Value::Float(f64::from(fraction))])); }
            events
        });
    }
}
