//! Manages drone balls in a system: orders, control, the drone brain and automatic engagement.
//! Client commands are in eve/client/script/ui/services/menuSvcExtras/droneFunctions.py.
//! Uses system actor state, drone specs and shared Sde; no tables directly.
//! Published category 18 drone types have no maxTargetRange (76) or
//! scanResolution (564) rows; both dogma defaults are zero. Zero range adds
//! no drone-local lock limit, and zero scan resolution locks immediately in
//! action range. Owner control and action range remain enforced.
//! Undelivered mining intents are transient actor state.
//! Automatic aggression is server policy: focus fire selects the lowest eligible
//! aggressor; otherwise sorted idle drones distribute round-robin by target ID.
//! The client names these preferences but does not specify a selection algorithm.
//! Salvage orders run the shared wreck recovery and carry real cargo home.
//! A reconnect command rebinds an owned, uncontrolled drone to the owner's
//! current ship under the shared launch quotas; control stays transient.
//! Combat and delegated attacks share native orbit pursuit: full-speed chase,
//! effective cruise speed only when it can keep pace, with a spatial dead band.
//! Skill and projection refreshes replace this profile in the resident spec.

use super::*;
use crate::services::mining::rounding::{MiningDraws, MiningInputs};
use std::sync::atomic::AtomicBool;
mod core;
mod contact;
mod movement;
pub(super) mod automatic;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DroneOrder { Idle, Engage(i64), Mine(i64), Salvage(Option<i64>), ReturnHome, ReturnBay, Assist(i64), Guard(i64) }

#[derive(Clone)]
pub(crate) struct DroneSpec {
    pub type_id: i32,
    pub bandwidth: f64,
    pub scan_resolution: f64,
    pub control_range: f64,
    pub max_target_range: f64,
    pub optimal_range: f64,
    pub orbit_range: f64,
    pub cruise_speed: f64,
    pub chase_distance: f64,
    pub duration_ms: f64,
    pub effect_id: Option<i32>,
}

pub(crate) struct PreparedDrone {
    pub(crate) ball: Ball,
    pub(crate) spec: DroneSpec,
    pub(crate) condition: crate::services::combat::ConditionSeed,
    pub(crate) fit: crate::services::fit::Fit,
    pub(crate) key: infinity_dogma::Key,
    /// Real owner's persisted NPC-ignore flag, installed onto the brain at registration.
    pub(crate) npc_ignored: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingMining {
    pub rock: i64,
    pub type_id: i32,
    pub inputs: MiningInputs,
    pub unit_volume: f64,
    pub draws: MiningDraws,
}

/// Domain order and work state. Controller, owner and contact live in
/// `controlled_craft`; `order_generation` only invalidates drone orders.
#[derive(Clone)]
pub(crate) struct DroneRecord {
    pub id: i64,
    pub order_generation: u64,
    pub order: DroneOrder,
    pub target: Option<i64>,
    pub state: i32,
    pub spec: DroneSpec,
    pub pending: Option<PendingMining>,
}

/// Owned copy that crosses an await: domain state plus the control scalars
/// observed in the same actor turn.
#[derive(Clone)]
pub(crate) struct DroneSnapshot {
    pub record: DroneRecord,
    pub control: controlled_craft::ControlSnapshot,
}
impl DroneSnapshot {
    pub(crate) fn id(&self) -> i64 { self.record.id }
    pub(crate) fn order_generation(&self) -> u64 { self.record.order_generation }
    pub(crate) fn owner(&self) -> i64 { self.control.owner }
    pub(crate) fn controller(&self) -> Option<i64> { self.control.controller }
    #[cfg(all(test, feature = "tests-space"))]
    pub(crate) fn controller_owner(&self) -> Option<i64> { self.control.controller_owner }
    #[cfg(all(test, any(feature = "tests-space", feature = "tests-runtime")))]
    pub(crate) fn order(&self) -> DroneOrder { self.record.order }
    pub(crate) fn pending(&self) -> Option<&PendingMining> { self.record.pending.as_ref() }
}

impl DroneRecord {
    pub(crate) fn view<'a>(&'a self, control: &'a controlled_craft::ControlRecord, owner: i64) -> DroneView<'a> {
        DroneView { record: self, control, owner }
    }
}

/// Borrowed domain view used inside one actor turn.
pub(crate) struct DroneView<'a> {
    record: &'a DroneRecord,
    control: &'a controlled_craft::ControlRecord,
    owner: i64,
}

impl DroneView<'_> {
    pub(crate) fn id(&self) -> i64 { self.record.id }
    pub(crate) fn owner(&self) -> i64 { self.owner }
    pub(crate) fn controller(&self) -> Option<i64> { self.control.controller }
    pub(crate) fn controller_owner(&self) -> Option<i64> { self.control.controller_owner }
    pub(crate) fn order_generation(&self) -> u64 { self.record.order_generation }
    pub(crate) fn order(&self) -> DroneOrder { self.record.order }
    pub(crate) fn target(&self) -> Option<i64> { self.record.target }
    pub(crate) fn state(&self) -> i32 { self.record.state }
    pub(crate) fn spec(&self) -> &DroneSpec { &self.record.spec }
    pub(crate) fn pending(&self) -> Option<&PendingMining> { self.record.pending.as_ref() }
}

#[derive(Clone, Copy)]
pub(crate) enum DronePhase { Begin, End }

#[derive(Clone)]
pub(crate) enum DroneAction {
    Cycle { drone: DroneSnapshot, target: i64, phase: DronePhase },
    Contact { drone: DroneSnapshot, return_to_bay: bool, carried: bool },
}

pub(crate) type DroneEffects = Arc<dyn Fn(&mut System, DroneAction) -> Option<NpcFuture> + Send + Sync>;

pub(in crate::space) struct Reservation { owner: i64, controller: i64, bandwidths: Vec<f64> }
/// Transient salvage work state owned by the brain; the durable cargo itself
/// is never mirrored here and is re-read inside every custody transaction.
#[derive(Default)]
struct DroneSalvage {
    /// Standing intent: reselect the owner's nearest wreck at event boundaries.
    auto: bool,
    /// A committed recovery is aboard and flies home for delivery.
    carried: bool,
    /// Delivery was refused: hold position until the next player command.
    blocked: bool,
    /// One durable end settlement is in flight; no further phase queues.
    in_flight: bool,
    /// An unproven settlement closed the work; only cold restore lifts it.
    unknown: bool,
    /// The work's effect and settlement identity, allocated only when work or
    /// target changes; `true` once salvage work has left and vetoes the
    /// in-flight durable write.
    fx: Option<std::sync::Arc<AtomicBool>>,
}
pub(in crate::space) struct DroneBrain {
    record: DroneRecord,
    effects: DroneEffects,
    lock_at: i64,
    locked: bool,
    cycle_at: i64,
    end_at: Option<i64>,
    combat_attempt: Option<crate::services::effects::space_source::PreparedCombatAttempt>,
    contact_queued: bool,
    kinematics: Option<crate::services::effects::propulsion::Kinematics>,
    announced: bool,
    npc_ignored: bool,
    salvage: DroneSalvage,
}
