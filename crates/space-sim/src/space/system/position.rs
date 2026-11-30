//! Ordered SetBallPosition placements and translations for actor-owned balls.
//! Mirrors destiny's SetBallPosition event; coordinates are transient actor
//! state, with no database work. Admission and consequences belong to callers.
use super::super::{add, Ball, System};
use infinity_core::vector::V3;
use super::event;
use marshal::Value;

/// A placement has a fixed world coordinate; a translation preserves the
/// ball's motion accumulated before this command reaches the ordered stream.
pub(crate) enum BallPosition {
    Absolute(V3),
    Relative(V3),
}

impl From<V3> for BallPosition {
    fn from(position: V3) -> Self {
        Self::Absolute(position)
    }
}

impl System {
    /// Queue carbonengine's SetBallPosition without replacing the ball.
    /// Resolve and validate the final coordinate before admission reports any
    /// success, including overflow from a finite translation and origin.
    pub(crate) fn set_ball_position(&mut self, ship: i64, position: impl Into<BallPosition>,
        guard: impl FnOnce(&Ball, &System) -> bool + Send + 'static,
    ) {
        let position = position.into();
        let coordinates = match &position { BallPosition::Absolute(v) | BallPosition::Relative(v) => v };
        if !coordinates.iter().all(|v| v.is_finite()) { return; }
        self.command(ship, move |ball, stamp, system| {
            let position = match position {
                BallPosition::Absolute(position) => position,
                BallPosition::Relative(displacement) => add(ball.pos, displacement),
            };
            if !position.iter().all(|v| v.is_finite()) || !guard(ball, system) { return Vec::new(); }
            ball.pos = position;
            vec![event(stamp, "SetBallPosition", vec![
                Value::Int(ship), Value::Float(position[0]), Value::Float(position[1]), Value::Float(position[2]),
            ])]
        });
    }
}
