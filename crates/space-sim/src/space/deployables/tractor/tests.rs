//! Failure-site actor facts shared by the real tractor scenarios.
use super::*;

impl System {
    pub(crate) fn automatic_tractor_diagnostic(&self, source: i64, target: Option<i64>) -> String {
        let selected = self.select_automatic_tractor_target(source);
        let row = self.deployable(source);
        let tractor = row.and_then(|row| row.tractor.as_ref());
        let target = target.or_else(|| tractor.and_then(|tractor| tractor.pull.as_ref()).map(|pull| pull.target))
            .or_else(|| selected.map(|(target, _)| target));
        let source_ball = self.ball(source).map(|ball| (ball.type_id, ball.owner_id, ball.free, ball.mode, ball.pos, ball.radius));
        let target_ball = target.and_then(|target| self.ball(target)).map(|ball|
            (ball.type_id, ball.owner_id, ball.free, ball.mode, ball.pos, ball.radius, &ball.slim));
        let pull = tractor.and_then(|tractor| tractor.pull.as_ref()).map(|pull|
            (pull.target, self.ball_token_current(pull.token), pull.stop.load(Ordering::Relaxed), self.tractor_bound(pull.target, source, &pull.stop)));
        let selected = selected.map(|(target, token)| (target, self.ball_token_current(token)));
        format!("source={source} ball={source_ball:?} lifecycle={:?} combat={:?} law={:?} tractor={:?} pull={pull:?} selected={selected:?} target={target:?} ball={target_ball:?} same_bubble={:?} bubbles={:?} entitlement={:?} gap={:?} actor_ms={} next_timer={:?}",
            row.map(|row| (row.deployment_id, row.current.phase, row.current.expires_at, row.lifecycle_owned())),
            self.combat_phase(source), self.actor_combat.get(&source).map(|record| &record.law),
            tractor.map(|tractor| (tractor.family, tractor.in_flight, tractor.definition.cycle_seconds,
                tractor.definition.velocity_m_s, tractor.definition.min_range_m, tractor.definition.max_range_m,
                tractor.definition.deploy.access_range_m, tractor.completed.len())),
            target.map(|target| self.same_bubble(source, target)),
            (self.bubble_of(source), target.and_then(|target| self.bubble_of(target))),
            target.map(|target| self.automatic_tractor_entitled(source, target)),
            target.and_then(|target| self.automatic_tractor_gap(source, target)),
            self.ms, self.timers.first_key_value().map(|(key, _)| key))
    }
}
