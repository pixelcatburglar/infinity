//! Typed pilot navigation commands and the recloner first-action admission.
//!
//! One `NavigationCommand` carries the same intent the michelle.py steering
//! calls used to express through closures. The admission compares the command
//! intent against the ball's current motion inside the actor turn: refused,
//! duplicate and unchanged commands never touch the arrival receipt, while a
//! real changed command reserves its prepared operation and waits on the
//! durable consume before it applies. Automatic motion (integration,
//! collisions, forced stops and housekeeping) never reaches this boundary.
use super::*;
use tokio::sync::oneshot;
impl System {
    /// Sample the completed segment at the actor's shared millisecond clock.
    pub fn sample_position(&self, id: i64) -> Option<infinity_core::vector::V3> {
        self.ball(id).map(|ball| ball.position_at(self.ms))
    }

    /// Clone only the requested ball and materialize its sampled position and velocity.
    pub fn sampled_ball(&self, id: i64) -> Option<Ball> {
        self.ball(id).map(|ball| {
            let mut sampled = ball.clone();
            (sampled.pos, sampled.vel) = ball.state_at(self.ms);
            sampled
        })
    }
}

/// One accepted steering intent, normalized from the request's arguments.
#[derive(Clone, Copy, Debug)]
pub(crate) enum NavigationCommand {
    Stop,
    SpeedFraction(f32),
    Point(infinity_core::vector::V3),
    /// A raw direction vector (`CmdGotoDirection`).
    Direction(infinity_core::vector::V3),
    /// Direction toward another ball's current position (`CmdAlignTo`).
    AlignTo { target: i64 },
    /// Direction toward a fixed destination point (`CmdAlignTo` bookmark).
    AlignToPoint { point: infinity_core::vector::V3 },
    Follow { target: i64, range: f32 },
    Orbit { target: i64, range: f32 },
}

/// The result of one actor admission turn for a navigation command.
pub(crate) enum NavAdmission {
    /// Apply through the ordinary queue right away.
    Ordinary,
    /// Refused, unchanged, or busy under another in-flight first action: the
    /// ordinary wire result stands and no arrival SQL happened.
    Unchanged,
    /// The durable consume is in flight; the original call awaits it.
    Pending(oneshot::Receiver<Result<crate::space::recloner::actions::Resolution, infinity_service::call::CallError>>),
}

/// A stationary ship starts moving once a heading or follow is accepted
/// (the client sends 1.0 separately too).
fn ensure_moving(b: &mut Ball, tick: i64, ev: &mut Vec<Value>) {
    if b.speed_fraction <= 0.0 {
        b.set_speed_fraction(1.0);
        ev.push(event(tick, "SetSpeedFraction", vec![Value::Int(b.id), Value::Float(1.0)]));
    }
}

impl NavigationCommand {
    /// Whether the command changes this ball's motion intent: mode,
    /// destination, follow target/range or throttle. A refused or identical
    /// request is not a first successful action.
    fn changed(&self, s: &System, ship: i64) -> bool {
        let Some(b) = s.ball(ship) else { return false };
        match self {
            Self::Stop => b.mode != MODE_STOP,
            Self::SpeedFraction(fraction) => b.speed_fraction != fraction.clamp(0.0, 1.0),
            Self::Point(point) => {
                b.mode != MODE_GOTO || b.goto != *point || b.speed_fraction <= 0.0
            }
            Self::Direction(dir) => {
                let point = add(b.pos, scale(norm(*dir), GOTO_DIRECTION_REACH));
                b.mode != MODE_GOTO || b.goto != point || b.speed_fraction <= 0.0
            }
            Self::AlignTo { target } => {
                let Some(target_pos) = s.ball(*target).map(|ball| ball.pos) else { return false };
                let point = add(b.pos, scale(norm(sub(target_pos, b.pos)), GOTO_DIRECTION_REACH));
                b.mode != MODE_GOTO || b.goto != point || b.speed_fraction <= 0.0
            }
            Self::AlignToPoint { point: target } => {
                let point = add(b.pos, scale(norm(sub(*target, b.pos)), GOTO_DIRECTION_REACH));
                b.mode != MODE_GOTO || b.goto != point || b.speed_fraction <= 0.0
            }
            Self::Follow { target, range } => {
                b.mode != MODE_FOLLOW || b.follow_id != *target || b.follow_range != *range
            }
            Self::Orbit { target, range } => {
                b.mode != MODE_ORBIT || b.follow_id != *target || b.follow_range != *range
            }
        }
    }

    /// Apply the command inside the ordered stream, mirroring the wire events
    /// the service emitted per accepted request.
    pub(crate) fn apply(self, b: &mut Ball, t: i64, s: &System) -> Vec<Value> {
        match self {
            Self::Stop => {
                b.stop();
                vec![event(t, "Stop", vec![Value::Int(b.id)])]
            }
            Self::SpeedFraction(fraction) => {
                b.set_speed_fraction(fraction);
                vec![event(t, "SetSpeedFraction", vec![Value::Int(b.id), Value::Float(b.speed_fraction as f64)])]
            }
            Self::Point(point) => {
                if !b.goto_point(point) { return vec![]; }
                let mut ev = vec![event(t, "GotoPoint", vec![Value::Int(b.id), Value::Float(point[0]), Value::Float(point[1]), Value::Float(point[2])])];
                ensure_moving(b, t, &mut ev);
                ev
            }
            Self::Direction(dir) => {
                if !b.goto_direction(dir) { return vec![]; }
                let mut ev = vec![event(t, "GotoDirection", vec![Value::Int(b.id), Value::Float(dir[0]), Value::Float(dir[1]), Value::Float(dir[2])])];
                ensure_moving(b, t, &mut ev);
                ev
            }
            Self::AlignTo { target } => {
                let Some(target_pos) = s.ball(target).map(|ball| ball.pos) else { return vec![] };
                let dir = sub(target_pos, b.pos);
                if !b.goto_direction(dir) { return vec![]; }
                let mut ev = vec![event(t, "GotoDirection", vec![Value::Int(b.id), Value::Float(dir[0]), Value::Float(dir[1]), Value::Float(dir[2])])];
                ensure_moving(b, t, &mut ev);
                ev
            }
            Self::AlignToPoint { point } => {
                let dir = sub(point, b.pos);
                if !b.goto_direction(dir) { return vec![]; }
                let mut ev = vec![event(t, "GotoDirection", vec![Value::Int(b.id), Value::Float(dir[0]), Value::Float(dir[1]), Value::Float(dir[2])])];
                ensure_moving(b, t, &mut ev);
                ev
            }
            Self::Follow { target, range } => {
                let Some(target_ball) = s.ball(target) else { return vec![] };
                if !b.follow_ball(target_ball, range) { return vec![]; }
                let mut ev = vec![event(t, "FollowBall", vec![Value::Int(b.id), Value::Int(target), Value::Float(range as f64)])];
                ensure_moving(b, t, &mut ev);
                ev
            }
            Self::Orbit { target, range } => {
                let Some(target_ball) = s.ball(target) else { return vec![] };
                if !b.orbit(target_ball, range) { return vec![]; }
                let mut ev = vec![event(t, "Orbit", vec![Value::Int(b.id), Value::Int(target), Value::Float(range as f64)])];
                ensure_moving(b, t, &mut ev);
                ev
            }
        }
    }
}

impl System {
    /// Admit one pilot navigation command. The existing immobile and mode
    /// refusals keep their place; a recloner-protected ball additionally
    /// compares the command intent and reserves its first action. A competing
    /// in-flight action keeps its entry; the new command is not consumed.
    pub(crate) fn navigation_admission(&mut self, ship: i64, command: NavigationCommand) -> NavAdmission {
        if self.structure_access_held(ship) {return NavAdmission::Unchanged;}
        // A superweapon's immobility deadline refuses steering outright; the
        // arrival jump cloak stays since no command was accepted.
        if self.super_weapon_immobile_until(ship).is_some_and(|until| until > self.now_ms()) { return NavAdmission::Unchanged; }
        if crate::services::effects::active_cycle::mode_locked(self, ship) { return NavAdmission::Unchanged; }
        self.abort_safe_logoff(ship, crate::space::safe_logoff::Reason::Movement);
        if command.changed(self, ship) { self.break_skyhook_links(ship); }
        if !self.recloning_protected(ship, infinity_core::time::filetime_now()) { return NavAdmission::Ordinary; }
        if !command.changed(self, ship) { return NavAdmission::Unchanged; }
        let operation = crate::space::recloner::actions::PreparedArrivalOperation::Navigation(
            crate::space::recloner::actions::PreparedNavigation::Command(command));
        let Some(action) = self.begin_arrival_action(ship, operation) else { return NavAdmission::Unchanged; };
        let (tx, rx) = oneshot::channel();
        action.set_reply(tx);
        if self.try_defer(crate::space::recloner::actions::consume(action.clone())) {
            NavAdmission::Pending(rx)
        } else {
            self.rollback_arrival_action(&action);
            NavAdmission::Unchanged
        }
    }
}
