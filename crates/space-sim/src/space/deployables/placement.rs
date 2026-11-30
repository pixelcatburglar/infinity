//! Shared actor placement for component-driven mobile deployments.
//! Samples source motion and obstacle surfaces once at manual admission.
use crate::space::System;
impl System {
    pub(crate) fn component_drop_position(&self, ship: i64, radius: f64, range: f64, group_limits: &[(i32, f64)], type_limits: &[(i32, f64)]) -> Option<[f64; 3]> {
        let ball = self.ball(ship)?;
        if ball.mode == crate::space::MODE_WARP || ball.cloak != 0 { return None; }
        let position = crate::space::add(self.sample_position(ship)?, crate::space::scale(self.heading(ship)?, range));
        if !position.iter().all(|coordinate| coordinate.is_finite()) { return None; }
        let sde = self.sde()?;
        for other in self.balls() {
            let Some(group) = sde.types.get(other.type_id).and_then(|ty| ty.group_id) else { continue };
            let limit = group_limits.iter().find(|(id, _)| *id == group).map(|(_, range)| *range)
                .or_else(|| type_limits.iter().find(|(id, _)| *id == other.type_id).map(|(_, range)| *range));
            let Some(limit) = limit else { continue };
            let gap = crate::space::dist(position, self.sample_position(other.id)?) - radius - f64::from(other.radius);
            if !gap.is_finite() || gap < limit { return None; }
        }
        Some(position)
    }
}
