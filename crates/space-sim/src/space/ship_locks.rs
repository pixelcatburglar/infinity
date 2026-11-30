//! Physical-ship mutual exclusion shared by resident records and owned workers.
//! This is server-side admission coordination, not a client protocol or persistent
//! data source. Pins preserve gate identity across system and membership changes;
//! they do not prove residency, ownership or generation. Callers retain the
//! existing preparation and economy -> ship -> system gate order.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

#[derive(Default)]
pub(super) struct Registry {
    entries: Mutex<HashMap<i64, Weak<AsyncMutex<Entry>>>>,
}

struct Entry {
    ship: i64,
    registry: Weak<Registry>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        let Some(registry) = self.registry.upgrade() else { return; };
        let mut entries = infinity_core::poison::lock_or_exit(registry.entries.lock());
        // Another pin may already have replaced this dead gate. Never remove
        // that live replacement while cleaning up the previous generation.
        if entries.get(&self.ship).is_some_and(|gate| gate.strong_count() == 0) {
            entries.remove(&self.ship);
        }
    }
}

/// A strong gate reference, independent of actor membership and lock ownership.
#[derive(Clone)]
pub(crate) struct ShipPin {
    gate: Arc<AsyncMutex<Entry>>,
}

/// Owned, Send mutual exclusion; move this into the worker that finishes publication.
#[must_use]
pub(crate) struct ShipGuard {
    _guard: OwnedMutexGuard<Entry>,
}

/// Owned guards acquired once in ascending, deduplicated physical ship order.
#[must_use]
pub(crate) struct ShipGuards {
    _guards: Vec<(i64, Option<ShipGuard>)>,
}

impl ShipGuard {
    /// The physical ship whose gate this guard owns.
    pub(crate) fn ship(&self) -> i64 { self._guard.ship }
}

impl ShipGuards {
    /// Borrow the complete held set in acquisition order without allocating.
    pub(crate) fn ships(&self) -> impl Iterator<Item = i64> + '_ {
        self._guards.iter().map(|(ship, _)| *ship)
    }
}

impl Registry {
    pub(super) fn pin(self: &Arc<Self>, ship: i64) -> ShipPin {
        let mut entries = infinity_core::poison::lock_or_exit(self.entries.lock());
        if let Some(gate) = entries.get(&ship).and_then(Weak::upgrade) {
            return ShipPin { gate };
        }
        let gate = Arc::new(AsyncMutex::new(Entry { ship, registry: Arc::downgrade(self) }));
        entries.insert(ship, Arc::downgrade(&gate));
        ShipPin { gate }
    }
}

impl super::World {
    /// Pin a physical ship without loading a system or proving residency.
    pub(crate) fn pin_ship(&self, ship: i64) -> ShipPin {
        self.ship_locks.pin(ship)
    }

    /// Single-ship admission has no collection or per-request gate allocation
    /// while a resident, waiter or owner keeps the physical gate alive.
    pub(crate) async fn lock_ship(&self, ship: i64) -> ShipGuard {
        ShipGuard { _guard: self.pin_ship(ship).gate.lock_owned().await }
    }

    /// Build one collection, sort and deduplicate once, then acquire in order.
    pub(crate) async fn lock_ships(&self, ships: &[i64]) -> ShipGuards {
        let mut guards: Vec<_> = ships.iter().map(|&ship| (ship, None)).collect();
        guards.sort_unstable_by_key(|entry| entry.0);
        guards.dedup_by_key(|entry| entry.0);
        for (ship, guard) in &mut guards {
            *guard = Some(self.lock_ship(*ship).await);
        }
        ShipGuards { _guards: guards }
    }
}
