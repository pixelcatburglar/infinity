//! Mobile deployable deployment, phase lifecycle and terminals.
//! The client reaches Drop and Scoop through `ship`, anchorDrop/anchorLift
//! through `dogmaIM`, and owner cargo, fitting and reinforcement through the
//! space-component extensions on published Mobile Homes types. Definitions
//! come from the SDE decay, deploy, activate, reinforce, cargoBay and fitting
//! components and the retained fields-deployables policy; lifecycle rows live
//! in `game.space_item_state`. Depot cargo, owner scoop and the ejected-can
//! terminal ride the same durable operation. Cynosural sources, micro-jump units,
//! scan inhibitors and observatories share deployment, activation and expiry,
//! and refuse Scoop when their SDE component does not provide it.
pub(crate) mod placement;
pub(crate) mod operations;
pub mod jobs;
pub(crate) mod cargo;
pub(crate) mod terminal;
pub(crate) mod tractor;
pub(crate) mod cyno;
pub(crate) mod micro_jump;
pub(crate) mod remaining;

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
/// Surface interaction range in metres (`menusvc.DEFAULT_INTERACTION_RANGE` widened by the contract).
pub(crate) const SURFACE_RANGE_M: f64 = 5_000.0;

/// Lifecycle kinds stored on `game.space_item_state`.
pub(crate) const KIND_DISRUPTOR: &str = "mobile_warp_disruptor";
/// One published Mobile Homes depot: deploying, active and reinforced phases.
pub(crate) const KIND_DEPOT: &str = "mobile_depot";
/// Automatic tractor consumer on the shared lifecycle.
pub(crate) const KIND_TRACTOR: &str = "mobile_tractor_unit";
/// Published mobile cynosural beacon, with no retrieval interaction.
pub(crate) const KIND_CYNO: &str = "mobile_cyno_beacon";
/// Remaining ordinary component deployables; all published profiles forbid Scoop.
pub(crate) const KIND_MICRO_JUMP: &str = "mobile_micro_jump_unit";
pub(crate) const KIND_SCAN_INHIBITOR: &str = "mobile_scan_inhibitor";
pub(crate) const KIND_OBSERVATORY: &str = "mobile_observatory";

pub(crate) fn remaining_kind(kind: &str) -> bool {
    matches!(kind, KIND_MICRO_JUMP | KIND_SCAN_INHIBITOR | KIND_OBSERVATORY)
}
/// The persistent can a depot terminal ejects its surviving cargo into. It is
/// an ordinary container with its own lifecycle row, never depot behaviour.
pub(crate) use cargo::KIND_DEPOT_CONTAINER;

/// Phases stored on the lifecycle row: classic anchor phases.
pub(crate) const PHASE_UNANCHORED: &str = "unanchored";
pub(crate) const PHASE_ANCHORING: &str = "anchoring";
pub(crate) const PHASE_ANCHORED: &str = "anchored";
pub(crate) const PHASE_UNANCHORING: &str = "unanchoring";
/// Depot phases: the activation countdown, the usable stable phase and the
/// shield reinforcement countdown.
pub(crate) const PHASE_DEPLOYING: &str = "deploying";
pub(crate) const PHASE_ACTIVE: &str = "active";
pub(crate) const PHASE_REINFORCED: &str = "reinforced";
