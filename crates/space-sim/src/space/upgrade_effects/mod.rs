//! Committed sovereignty upgrade sources in the one solar-system actor.
//! Mirrors sovereignty upgrade effective states and ordinary dogma consumers.
//! Definitions are retained immutable content; online identities and clocks
//! come only from the committed infrastructure snapshot. No Lua or SQL runs
//! during fit access, module cycles, NPC decisions or destiny ticks.
pub(crate) mod sites;
mod source;
#[cfg(all(test, any(feature = "tests-space", feature = "tests-content")))]
pub(crate) mod testing;
#[cfg(all(test, feature = "tests-space"))]
mod tests;

use std::sync::Arc;
use crate::services::sov_upgrades::model::UpgradeEffectsSnapshot;
use super::{System, World};

#[derive(Default)]
pub(super) struct State {
    snapshot: Option<UpgradeEffectsSnapshot>,
    modifiers: Arc<[infinity_dogma::system::SystemModifier]>,
}

/// Await actual actor application, rather than merely enqueueing it.
pub(crate) async fn publish(world: &Arc<World>, snapshot: UpgradeEffectsSnapshot) {
    let hub = snapshot.hub;
    crate::services::exploration::upgrades::remember(&snapshot.site_clocks);
    world.with(snapshot.system, move |system| source::replace(system, snapshot)).await;
    if let Err(error) = crate::services::exploration::upgrades::reconcile(&world.db, world, hub).await {
        tracing::warn!(hub, ?error, "reconciling committed upgrade sites");
    }
}

/// Synchronous outbox publication uses the identical actor replacement path.
pub(crate) fn queue(world: &World, snapshot: UpgradeEffectsSnapshot) {
    let weak = world.weak.clone();
    tokio::spawn(async move {
        let Some(world) = weak.upgrade() else { return };
        publish(&world, snapshot).await;
    });
}

/// The authoritative cold loader recovers the source before admitting fits.
pub(crate) fn recover(system: &mut System, snapshot: UpgradeEffectsSnapshot) {
    source::replace(system, snapshot);
}

impl System {
    pub(crate) fn upgrade_modifiers(&self) -> Arc<[infinity_dogma::system::SystemModifier]> {
        self.upgrade_effects.modifiers.clone()
    }
}
