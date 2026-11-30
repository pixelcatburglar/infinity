//! Owned destination population budget for one Conduit cohort. This is part of
//! the existing pilot queue owner; keys are consumed only after whole-group
//! admission and restored on rollback. No SQL or separate population authority.
use super::*;

pub(super) struct Admission {
    pilots: Arc<Pilots>,
    system: i64,
    characters: Vec<i64>,
    keys: Vec<(i64, i64)>,
    committed: bool,
}

impl Admission {
    pub(super) fn reserve(pilots: Arc<Pilots>, system: i64, characters: Vec<i64>, population: usize)
        -> Result<Self, CallError> {
        let mut queues = infinity_core::poison::lock_or_exit(pilots.queues.lock());
        let q = queues.entry(system).or_default();
        let now = filetime_now();
        q.keys.retain(|_, issued| now - *issued < JUMP_KEY_LIFE * FILETIME_SECOND);
        let keyed = characters.iter().filter(|id| q.keys.contains_key(id)).count();
        let unkeyed = characters.len() - keyed;
        let budget = population + q.keys.len() + q.reserved.len() + unkeyed;
        let waiting_ahead = q.waiting.iter().any(|id| !characters.contains(id));
        if characters.iter().any(|id| q.reserved.contains(id))
            || (pilots.capacity != 0 && (budget > pilots.capacity || (unkeyed != 0 && waiting_ahead))) {
            // Refusal changes neither keys nor reserved capacity. The real
            // queue still owns ordering and notification for these pilots.
            for &id in &characters {
                if !q.keys.contains_key(&id) && !q.waiting.contains(&id) { q.waiting.push(id); }
            }
            return Err(unavailable());
        }
        let keys = characters.iter().filter_map(|id| q.keys.remove(id).map(|at| (*id, at))).collect();
        q.reserved.extend(characters.iter().copied());
        drop(queues);
        Ok(Self { pilots, system, characters, keys, committed: false })
    }

    pub(super) fn commit(&mut self) { self.committed = true; }
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut queues = infinity_core::poison::lock_or_exit(self.pilots.queues.lock());
        if let Some(q) = queues.get_mut(&self.system) {
            for id in &self.characters { q.reserved.remove(id); }
            if self.committed { q.waiting.retain(|id| !self.characters.contains(id)); }
            else { q.keys.extend(self.keys.drain(..)); }
        }
    }
}

/// Qualification scope and epoch reservations survive transaction retries.
/// Abort releases only the reservation; no qualification history has changed.
pub(super) struct Scopes {
    world: Arc<World>,
    system: i64,
    characters: Vec<i64>,
}

impl Scopes {
    pub(super) async fn prepare(world: Arc<World>, system: i64,
        scopes: Vec<(i64, crate::space::combat_facts::boundaries::Boundary)>) -> Result<Self, CallError> {
        let owner = world.clone();
        world.with(system, move |s| {
            s.prepare_conduit_scopes(&scopes).map_err(|_| unavailable())?;
            let characters = scopes.iter().map(|(id, _)| *id).collect();
            Ok(Self { world: owner, system, characters })
        }).await.ok_or_else(unavailable)?
    }
}

impl Drop for Scopes {
    fn drop(&mut self) {
        let characters = std::mem::take(&mut self.characters);
        self.world.post(self.system, move |s| s.release_conduit_scopes(&characters));
    }
}
