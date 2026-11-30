//! Actor reservations and owned-worker admission for condition boundaries.
//! Ship transitions consume actor condition and fact checkpoints; persistence
//! and publication remain with their business roots, not this admission layer.

use super::*;
impl System {
    pub(crate) fn begin_condition_transitions(&mut self, ids: &[i64]) -> Option<CombatTransition> {
        let mut entries: Vec<(u64, crate::space::combat::ActorConditionSnapshot)> = Vec::with_capacity(ids.len());
        for &id in ids {
            let Some((token, snapshot)) = self.begin_combat_transition(id) else {
                for (token, snapshot) in entries {
                    self.cancel_combat_transition(snapshot.item_id, token, snapshot.generation);
                }
                return None;
            };
            entries.push((token, snapshot));
        }
        let facts = match crate::space::snapshot::capture_fact_checkpoint(self) {
            Ok(facts) => facts,
            Err(error) => {
                tracing::warn!(target: "infinity_server::space::system::boarding", ?error, system = self.id, "combat facts checkpoint refused");
                for (token, snapshot) in entries {
                    self.cancel_combat_transition(snapshot.item_id, token, snapshot.generation);
                }
                return None;
            }
        };
        let scopes = ids.iter().filter_map(|id| self.ball(*id).and_then(|ball| ball.char_id))
            .filter_map(|character| self.combat_character_scope(character).map(|scope| (character, scope))).collect();
        Some(CombatTransition { world: self.world.clone(), system: self.id, entries, facts, held_loaded: None,
            ship_hold: None, scopes, armed: true })
    }

    /// Submit an admitted transition without coupling its lifetime to the receipt.
    /// A closed worker restores every reservation in this actor turn.
    pub(crate) fn defer_condition_transition<F>(
        &mut self, mut transition: CombatTransition,
        make: impl FnOnce(CombatTransition) -> F,
    ) -> bool
    where F: Future<Output = ()> + Send + 'static {
        let reservations: Vec<_> = transition.entries.iter().map(|(token, state)|
            (state.item_id, *token, state.generation)).collect();
        transition.disarm();
        let job = make(transition);
        if self.deferred_jobs.as_ref().is_some_and(|tx| tx.send(Box::pin(job)).is_ok()) {
            true
        } else {
            for (ship, token, generation) in reservations {
                self.cancel_combat_transition(ship, token, generation);
            }
            false
        }
    }
}
