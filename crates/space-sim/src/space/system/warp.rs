//! Ordinary warp request geometry and actor-owned route lifecycle.
//! Destiny movement uses the native ballpark warp command; route intent is transient.
//! Queued routes retain the identity of their original ball.

use super::*;
use super::warp_arrival::WarpArrivalId;

/// Server policy: minimum clearance from an object when warping to it, in metres.
const MIN_OBJECT_WARP_CLEARANCE: f64 = 2500.0;

#[derive(Clone, Copy, Debug)]
pub(crate) enum WarpDestination {
    Ordinary { point: infinity_core::vector::V3, object_radius: Option<f64>, min_range: f64 },
    Exact(infinity_core::vector::V3),
    Site { point: infinity_core::vector::V3, min_range: f64, site_id: i64 },
}

impl WarpDestination {
    pub(crate) fn is_valid(self) -> bool {
        match self {
            Self::Ordinary { point, object_radius, min_range } => point.iter().all(|v| v.is_finite())
                && object_radius.is_none_or(f64::is_finite) && min_range.is_finite(),
            Self::Exact(point) => point.iter().all(|v| v.is_finite()),
            Self::Site { point, min_range, site_id } => point.iter().all(|v| v.is_finite()) && min_range.is_finite() && site_id > 0,
        }
    }
}

pub(super) struct WarpIntent {
    pub(super) generation: (Option<u64>, Option<u64>),
    pub(super) pending: bool,
    pub(super) ordinary: bool,
    pub(super) full: bool,
    pub(super) arrival: Option<WarpArrivalId>,
    pub(super) legacy_fact: Option<u64>,
    pub(super) site_id: Option<i64>,
}

/// Stand-off for an ordinary warp: object clearance against hull surfaces, or a
/// nonnegative range to a bare point.
pub(crate) fn ordinary_warp_standoff(
    object_radius: Option<f64>, ship_radius: f64, min_range: f64,
) -> f64 {
    match object_radius {
        Some(radius) => radius + ship_radius + min_range.max(MIN_OBJECT_WARP_CLEARANCE),
        None => min_range.max(0.0),
    }
}

fn warp_command(b: &mut Ball, t: i64, factor: i64, destination: WarpDestination) -> (WarpOutcome, Vec<Value>) {
    let (point, stand_off) = match destination {
        WarpDestination::Ordinary { point, object_radius, min_range } => {
            (point, ordinary_warp_standoff(object_radius, b.radius as f64, min_range))
        }
        WarpDestination::Exact(point) => (point, 0.0),
        WarpDestination::Site { point, min_range, .. } => (point, ordinary_warp_standoff(None, b.radius as f64, min_range)),
    };
    let outcome = b.warp_to(point, stand_off, factor);
    let events = match outcome {
        WarpOutcome::Ignored => vec![],
        WarpOutcome::Approach => vec![event(t, "GotoPoint", vec![Value::Int(b.id), Value::Float(point[0]), Value::Float(point[1]), Value::Float(point[2])])],
        WarpOutcome::Align => {
            b.set_speed_fraction(1.0);
            vec![
                event(t, "WarpTo", vec![Value::Int(b.id), Value::Float(point[0]), Value::Float(point[1]), Value::Float(point[2]), Value::Float(stand_off), Value::Int(factor)]),
                event(t, "SetSpeedFraction", vec![Value::Int(b.id), Value::Float(1.0)]),
                special_fx(t, b.id, None, None, None, "effects.Warping", false, 1, 0,
                    Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION), 0, None, 0, Value::None),
            ]
        }
    };
    (outcome, events)
}

impl System {
    pub(super) fn cancel_warp_intent(&mut self, ship: i64) {
        if let Some(intent) = self.warp_exits.remove(&ship) {
            if let Some(token) = intent.legacy_fact { self.cancel_warp_completed(token); }
            if let Some(id) = intent.arrival { self.release_warp_arrival(id); }
        }
    }

    pub(super) fn detach_warp_arrival(&mut self, ship: i64) {
        let Some(intent) = self.warp_exits.get_mut(&ship) else { return };
        let id = intent.arrival.take();
        if !intent.ordinary { self.warp_exits.remove(&ship); }
        if let Some(id) = id { self.release_warp_arrival(id); }
    }

    /// Queue a Stop for a ship whose accepted warp is still aligning: the
    /// command rechecks the captured combat membership and fires only while
    /// the ball is in warp mode without a committed effect stamp.
    pub(in crate::space) fn stop_aligning_warp(&mut self, target: i64, generation: u64) {
        self.command(target, move |ball, stamp, system| {
            if system.combat_membership_generation(target) == Some(generation)
                && ball.mode == MODE_WARP && ball.effect_stamp < 0
            {
                ball.stop();
                vec![event(stamp, "Stop", vec![Value::Int(target)])]
            } else {
                Vec::new()
            }
        });
    }

    /// Queue one warp request into the scene action prefix. Position and
    /// bubble changes ride the same ordered stream; real warp exits still
    /// invalidate only their own original rules.
    pub(crate) fn queue_warp(&mut self, ship: i64, factor: i64, destination: WarpDestination, arrival: Option<WarpArrivalId>) -> bool {
        if !destination.is_valid() || !self.balls.contains_key(&ship) { return false; }
        let arrival = arrival.filter(|id| self.retain_warp_arrival(*id));
        let token = self.capture_ball(ship).expect("existing warp ship");
        let generation = (self.persistent_generation(ship), self.combat_membership_generation(ship));
        let site_id = match destination { WarpDestination::Site { site_id, .. } => Some(site_id), _ => None };
        self.actions.push_back((self.current_time, Box::new(move |s, stamp| {
            if !s.ball_token_current(token) || (s.persistent_generation(ship), s.combat_membership_generation(ship)) != generation {
                if let Some(id) = arrival { s.release_warp_arrival(id); }
                return;
            }
            if crate::services::effects::active_cycle::mode_locked(s, ship)
                || s.with_combat_fit(ship, |fit, key, _|
                    fit.dogma.value(key, infinity_core::consts::dogma::ATTR_WARP_SCRAMBLE_STATUS) > 0.0).unwrap_or(false) {
                if let Some(id) = arrival { s.release_warp_arrival(id); }
                return;
            }
            let mut outcome = WarpOutcome::Ignored;
            let collisions = s.scene_action_collisions();
            s.apply_command(ship, stamp, collisions, |ball, stamp, _| {
                let (actual, events) = warp_command(ball, stamp, factor, destination);
                outcome = actual;
                events
            });
            match outcome {
                WarpOutcome::Align => {
                    s.cancel_warp_intent(ship);
                    s.warp_exits.insert(ship, WarpIntent { generation, ordinary: true, pending: true, full: true, arrival, legacy_fact: None, site_id });
                }
                WarpOutcome::Approach => {
                    s.cancel_warp_intent(ship);
                    if let Some(id) = arrival { s.complete_warp_arrival(id); }
                }
                WarpOutcome::Ignored => {
                    s.detach_warp_arrival(ship);
                    if let Some(intent) = s.warp_exits.get_mut(&ship) {
                        intent.site_id = site_id;
                        if intent.full { intent.arrival = arrival; }
                        else if let Some(id) = arrival { s.release_warp_arrival(id); }
                    } else if let Some(id) = arrival {
                        s.warp_exits.insert(ship, WarpIntent { generation, ordinary: false, pending: false, full: true, arrival: Some(id), legacy_fact: None, site_id });
                    }
                }
            }
        })));
        true
    }
}

#[cfg(all(test, feature = "tests-space"))] mod tests;
