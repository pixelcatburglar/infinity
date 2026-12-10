//! Runs drone control, orders, movement and action cycles in the system actor.
//! Client commands are in eve/client/script/ui/services/menuSvcExtras/droneFunctions.py.
//! Uses actor state, drone specs and shared Sde; no tables directly.
//! Orders and controller state are not restored after restart.
//! Each brain carries its real owner's projected GM NPC-ignore scalar, which
//! outlives the owner's pilot presence and is cleared when the drone is abandoned.
//! Abandoning also detaches the owner domain from the drone's resident fit:
//! its own node, overrides, condition and incoming projections are kept, and
//! the old owner still receives the final own-fit attribute delta before the
//! state change that unloads the drone client-side. Launch re-syncs the
//! owner domain's live runtime modifier sources onto the prepared fit.
//! Salvage orders run one real cycle per wreck, hold the work's single effect
//! activation here, and carry committed cargo home for contact delivery.
//! An unproven settlement latches the work closed until cold restore
//! re-reads the real cargo.
//! Reconnect rebinds an owned, uncontrolled drone to the owner's current ship
//! under the same launch-capacity fold; control and orders stay transient.

use infinity_core::time::{MILLISECONDS_PER_SECOND};
use crate::services::effects::projection::ProjectionSource;
use super::*;
use infinity_core::consts::{*, dogma::*};
use crate::space::combat::inputs::FitDeltaSources;
use crate::space::targeting::next_generation as generation;
use std::sync::atomic::{AtomicBool, Ordering};
use crate::services::effects::{registry::{self, EffectFlag}, EffectKind};
use crate::space::system::presentation::{FxRetention, ModuleFx};

mod reconnect;

/// Server movement policy: converge inside the action/contact boundary, not at it.
const DRONE_APPROACH_RANGE_FACTOR: f64 = 0.5;


impl System {
    /// The real owner's NPC-ignore flag projected onto this brain; cleared on abandon.
    pub(in crate::space) fn drone_npc_ignored(&self, id: i64) -> bool {
        self.drones.get(&id).is_some_and(|b| b.npc_ignored)
    }
    /// Apply the committed flag to every brain whose ball still names `owner`.
    pub(in crate::space) fn set_owned_drone_npc_ignored(&mut self, owner: i64, ignored: bool) {
        let ids: Vec<_> = self.drones.keys().copied().filter(|&id| self.craft_owner(id) == Some(owner)).collect();
        for id in ids {
            if let Some(brain) = self.drones.get_mut(&id) { brain.npc_ignored = ignored; }
        }
    }
    /// Borrowed domain view. The owner is the live ball owner.
    pub(crate) fn drone(&self, id: i64) -> Option<drone::DroneView<'_>> {
        let brain = self.drones.get(&id)?;
        let control = self.controlled_craft.get(&id)?;
        Some(brain.record.view(control, self.ball(id)?.owner_id))
    }
    /// Owned domain view for a closure that crosses an await.
    pub(crate) fn drone_snapshot(&self, id: i64) -> Option<drone::DroneSnapshot> {
        Some(drone::DroneSnapshot { record: self.drones.get(&id)?.record.clone(), control: self.control_snapshot(id)? })
    }
    pub(crate) fn drone_store_combat_attempt(&mut self, id: i64, generation: u64, attempt: crate::services::effects::space_source::PreparedCombatAttempt) {
        if let Some(brain) = self.drones.get_mut(&id).filter(|b| b.record.order_generation == generation) {
            brain.combat_attempt = Some(attempt);
        }
    }
    pub(crate) fn drone_take_combat_attempt(&mut self, id: i64, generation: u64) -> Option<crate::services::effects::space_source::PreparedCombatAttempt> {
        self.drones.get_mut(&id).filter(|b| b.record.order_generation == generation)?.combat_attempt.take()
    }
    pub(crate) fn drones(&self) -> impl Iterator<Item = drone::DroneView<'_>> {
        self.drones.values().filter_map(|brain| {
            let control = self.controlled_craft.get(&brain.record.id)?;
            let owner = self.ball(brain.record.id)?.owner_id;
            Some(brain.record.view(control, owner))
        })
    }
    pub(crate) fn drone_ship_live(&self, owner: i64, ship: i64) -> bool {
        self.ball(ship).is_some_and(|b| b.char_id == Some(owner) && b.cloak == 0 && b.mode != MODE_WARP)
    }
    /// Whether the brain's transport marker is set; the marker is a hint only,
    /// the durable children are re-read inside every custody transaction.
    pub(crate) fn drone_carries_cargo(&self, id: i64) -> bool {
        self.drones.get(&id).is_some_and(|b| b.salvage.carried)
    }
    /// Whether a refused delivery holds the drone for the next player command.
    pub(crate) fn drone_delivery_blocked(&self, id: i64) -> bool { self.drones.get(&id).is_some_and(|b| b.salvage.blocked) }
    /// Mark durable cargo aboard for a still-owned drone after the one
    /// command-time cold discovery. A drone already on salvage work turns
    /// home with the cargo before its order starts new wreck work.
    pub(crate) fn drone_mark_carried(&mut self, id: i64, owner: i64) -> bool {
        if self.craft_owner(id) != Some(owner) { return false; }
        let Some(b) = self.drones.get_mut(&id) else { return false };
        b.salvage.carried = true;
        if !matches!(b.record.order, DroneOrder::Salvage(_)) { return true; }
        let Some(controller) = self.controlled_craft.get(&id).and_then(|control| control.controller) else { return true };
        self.salvage_stop(id);
        let Some(b) = self.drones.get_mut(&id) else { return true };
        b.record.state = DRONE_STATE_DEPARTING;
        b.locked = false; b.lock_at = 0; b.end_at = None; b.combat_attempt = None;
        self.notify_drone(id);
        self.drone_follow(id, controller, DRONE_SCOOP_RANGE);
        true
    }
    /// Admit one in-flight salvage end for the current order and target: one
    /// settlement per brain at a time, refused for stale or busy brains.
    /// Returns the combat membership, the work's cancel flag and the owner's
    /// notification sender.
    pub(crate) fn drone_salvage_admit(&mut self, id: i64, generation: u64, target: i64)
        -> Option<(u64, std::sync::Arc<AtomicBool>, Option<NotifyTx>)> {
        if !self.drone_current(id, generation) { return None; }
        let membership = self.combat_membership_generation(id)?;
        let b = self.drones.get(&id)?;
        let sender = self.craft_owner(id).and_then(|owner| self.pilot_sender(owner));
        if self.controlled_craft.get(&id).is_some_and(|control| control.contact_token().is_some()) || b.salvage.in_flight || b.salvage.carried || b.salvage.blocked || b.salvage.unknown { return None; }
        if !matches!(b.record.order, DroneOrder::Salvage(_)) || b.record.target != Some(target) { return None; }
        let cancelled = b.salvage.fx.clone()?;
        if cancelled.load(Ordering::Relaxed) { return None; }
        if !self.drone_valid(id, target, generation) { return None; }
        self.drones.get_mut(&id)?.salvage.in_flight = true;
        Some((membership, cancelled, sender))
    }
    /// The settlement's final admission view of one in-flight end: the same
    /// generation and membership plus `drone_valid`'s shared admission, and
    /// the drone still inside action range.
    pub(crate) fn drone_salvage_in_flight(&self, id: i64, generation: u64, target: i64, membership: u64) -> bool {
        let Some(b) = self.drones.get(&id) else { return false };
        if self.combat_membership_generation(id) != Some(membership) || !b.salvage.in_flight
            || !matches!(b.record.order, DroneOrder::Salvage(_)) || !self.drone_valid(id, target, generation) { return false; }
        self.sampled_ball(id).zip(self.sampled_ball(target)).is_some_and(|(me, victim)|
            (dist(me.pos, victim.pos) - f64::from(me.radius) - f64::from(victim.radius)).max(0.0) <= b.record.spec.optimal_range.max(0.0))
    }
    /// Clear the in-flight guard after a miss or an unavailable settle; the
    /// ordinary cycle re-arms.
    pub(crate) fn drone_salvage_resume(&mut self, id: i64, generation: u64) {
        if let Some(b) = self.drones.get_mut(&id).filter(|b| b.record.order_generation == generation) {
            b.salvage.in_flight = false;
        }
    }
    /// A committed recovery: cargo is aboard, the work's effect retires and
    /// the drone flies the load back to its controller.
    pub(crate) fn drone_salvage_carried(&mut self, id: i64, generation: u64) {
        if !self.drone_current(id, generation) { return; }
        let controller = self.drones.get(&id).and_then(|b| {
            (matches!(b.record.order, DroneOrder::Salvage(_)) && b.salvage.in_flight)
                .then_some(self.controlled_craft.get(&id).and_then(|control| control.controller)).flatten()
        });
        let Some(controller) = controller else { return; };
        self.salvage_stop(id);
        let Some(b) = self.drones.get_mut(&id) else { return };
        b.salvage.carried = true;
        b.record.target = Some(controller);
        b.record.state = DRONE_STATE_DEPARTING;
        b.locked = false; b.lock_at = 0; b.end_at = None; b.combat_attempt = None;
        self.notify_drone(id);
        self.drone_follow(id, controller, DRONE_SCOOP_RANGE);
    }
    /// Stop-and-hold: the contact is released and the drone waits in place
    /// for the next player command; the cargo stays aboard either way.
    pub(crate) fn drone_salvage_blocked(&mut self, id: i64, generation: u64) {
        let Some(b) = self.drones.get_mut(&id).filter(|b| b.record.order_generation == generation) else { return; };
        b.salvage.blocked = true;
        b.salvage.in_flight = false;
        b.contact_queued = false;
        self.release_contact(id, generation);
        self.drone_stop(id);
    }
    /// An unproven settlement latches the hold; no player order reopens it.
    pub(crate) fn drone_salvage_unknown(&mut self, id: i64, generation: u64) {
        self.drone_salvage_blocked(id, generation);
        if let Some(b) = self.drones.get_mut(&id).filter(|b| b.record.order_generation == generation) { b.salvage.unknown = true; }
    }
    /// A finished delivery: the transport ends and a standing automatic
    /// intent retargets this boundary; a one-off order goes idle.
    pub(crate) fn drone_salvage_delivered(&mut self, id: i64, generation: u64) {
        let owned = self.owns_contact(id, generation);
        if !self.drone_current(id, generation) && !owned { return; }
        let auto = {
            let Some(b) = self.drones.get_mut(&id) else { return };
            b.salvage.carried = false;
            b.salvage.in_flight = false;
            b.contact_queued = false;
            let auto = b.salvage.auto;
            self.release_contact(id, generation);
            auto
        };
        if !self.drone_current(id, generation) { return; }
        match self.drones.get(&id).map(|b| b.record.order) {
            Some(DroneOrder::Salvage(_)) if auto => self.salvage_retarget(id),
            // An explicit wreck keeps its one shot after the delivery.
            Some(DroneOrder::Salvage(Some(t))) => self.salvage_resume_manual(id, generation, t),
            // The ordinary return-home think branch finishes with its orbit.
            Some(DroneOrder::ReturnHome) => {}
            _ => self.drone_idle(id, generation),
        }
    }
    /// One private salvage-work exit: retire this work's effect activation
    /// and clear the in-flight guard. Every order change, idle, jam, loss,
    /// abandon and removal funnels through it.
    fn salvage_stop(&mut self, id: i64) {
        let fx = self.drones.get_mut(&id).and_then(|b| {
            b.salvage.in_flight = false;
            b.salvage.fx.take()
        });
        if let Some(fx) = fx {
            fx.store(true, Ordering::Relaxed);
            self.retire_fx_activation(ProjectionSource::Module(id), &fx);
        }
    }
    /// Mother-ship control distance for an order: salvage work measures the
    /// wreck's surface like the automatic picker; other work keeps the
    /// centre-to-centre distance.
    fn control_gap(order: DroneOrder, gap: f64, ship: &Ball, victim: &Ball) -> f64 {
        if matches!(order, DroneOrder::Salvage(_)) { (gap - f64::from(ship.radius) - f64::from(victim.radius)).max(0.0) } else { gap }
    }
    /// The owner's nearest visible wreck to the mother ship's sampled surface
    /// distance; ID breaks ties. One event-boundary pick over live balls.
    fn salvage_nearest(&self, owner: i64, ship: i64, control_range: f64) -> Option<i64> {
        let ship = self.ball(ship)?;
        let ship_pos = ship.position_at(self.ms);
        let sde = self.sde()?;
        self.balls()
            .filter(|b| b.owner_id == owner
                && sde.types.get(b.type_id).and_then(|t| t.group_id) == Some(GROUP_WRECK)
                && targeting::target_visible(*b))
            .map(|b| (b.id, (dist(ship_pos, b.position_at(self.ms)) - f64::from(ship.radius) - f64::from(b.radius)).max(0.0)))
            .filter(|&(_, surface)| control_range.is_finite() && surface <= control_range)
            .min_by(|(a, da), (b, db)| da.total_cmp(db).then_with(|| a.cmp(b)))
            .map(|(id, _)| id)
    }
    /// Event-boundary retarget for standing automatic salvage: adopt the
    /// nearest owned wreck, or stand idle with the intent kept.
    fn salvage_retarget(&mut self, id: i64) {
        let Some(d) = self.drone(id) else { return };
        if !matches!(d.order(), DroneOrder::Salvage(_)) { return; }
        let Some(controller) = d.controller() else {
            return;
        };
        let owner = d.owner();
        let control_range = d.spec().control_range;
        let current = d.target();
        drop(d);
        let picked = self.salvage_nearest(owner, controller, control_range);
        if picked.is_some() && picked == current { return; }
        self.salvage_stop(id);
        let Some(b) = self.drones.get_mut(&id) else { return };
        b.record.target = picked;
        b.locked = false; b.lock_at = 0; b.end_at = None; b.combat_attempt = None;
        b.record.state = if picked.is_some() { DRONE_STATE_APPROACHING } else { DRONE_STATE_IDLE };
        let range = b.record.spec.optimal_range.max(0.0);
        self.notify_drone(id);
        match picked {
            Some(target) => self.drone_follow(id, target, range),
            None => self.drone_stop(id),
        }
    }
    /// Resume an explicit order's deferred wreck after a delivery: it keeps
    /// its one shot only while it is still a live visible wreck inside the
    /// mother ship's control range.
    fn salvage_resume_manual(&mut self, id: i64, generation: u64, target: i64) {
        if !self.drone_current(id, generation) { return; }
        let Some(d) = self.drone(id) else { return };
        let Some(controller) = d.controller() else { drop(d); self.drone_idle(id, generation); return; };
        let order = d.order();
        let control_range = d.spec().control_range;
        drop(d);
        let valid = self.ball(controller).zip(self.ball(target)).is_some_and(|(ship, victim)|
            targeting::target_visible(victim)
                && self.sde().and_then(|sde| sde.types.get(victim.type_id)).and_then(|t| t.group_id) == Some(GROUP_WRECK)
                && control_range.is_finite()
                && Self::control_gap(order, dist(ship.position_at(self.ms), victim.position_at(self.ms)), &ship, &victim) <= control_range);
        if !valid { self.drone_idle(id, generation); return; }
        self.salvage_stop(id);
        let Some(b) = self.drones.get_mut(&id) else { return };
        b.record.target = Some(target);
        b.locked = false; b.lock_at = 0; b.end_at = None; b.combat_attempt = None;
        b.record.state = DRONE_STATE_APPROACHING;
        let range = b.record.spec.optimal_range.max(0.0);
        self.notify_drone(id);
        self.drone_follow(id, target, range);
    }
    /// The current wreck vanished or became invalid: a standing intent
    /// retargets at this boundary, an explicit order ends.
    fn salvage_boundary(&mut self, id: i64, generation: u64) {
        if !self.drone_current(id, generation) { return; }
        if self.drones.get(&id).is_some_and(|b| b.salvage.auto) {
            self.salvage_retarget(id);
        } else {
            self.drone_idle(id, generation);
        }
    }
    /// Enter salvage work on `target`: one fresh work identity per work or
    /// target change, then the shared sustained effect publication.
    fn salvage_begin(&mut self, id: i64, target: i64) {
        if !self.drones.get(&id).is_some_and(|b| b.salvage.fx.is_none() || b.record.target != Some(target)) { return; }
        self.salvage_stop(id);
        let generation = std::sync::Arc::new(AtomicBool::new(false));
        if let Some(b) = self.drones.get_mut(&id) { b.salvage.fx = Some(generation.clone()); }
        let Some((type_id, duration_ms, effect_id)) = self.drones.get(&id).map(|b| (b.record.spec.type_id, b.record.spec.duration_ms, b.record.spec.effect_id)) else { return };
        let Some(effect) = effect_id.and_then(|id| self.sde().and_then(|sde| registry::resolve(sde, id))) else { return };
        let Some(guid) = effect.guid.as_deref().and_then(|g| g.split(',').next()).map(str::to_owned) else { return };
        if !self.begin_fx_activation(ProjectionSource::Module(id), id, Some(target), generation.clone()) { return; }
        self.publish_module_fx(ProjectionSource::Module(id), &generation, ModuleFx {
            module: FxModule::Item { item: Some(id), type_id },
            guid, charge: None, offensive: effect.has(EffectFlag::Offensive),
            duration_ms, repeat: -1, graphic_info: Value::None,
        }, true, FxRetention::Current);
    }
    pub(crate) fn reserve_drone_launch(&mut self, owner: i64, controller: i64, bandwidths: &[f64], max_active: f64, total_bandwidth: f64) -> Option<u64> {
        self.drone_quota(owner, controller, bandwidths, max_active, total_bandwidth).ok()?;
        let token = generation();
        self.drone_reservations.insert(token, Reservation { owner, controller, bandwidths: bandwidths.to_vec() });
        Some(token)
    }
    pub(in crate::space) fn complete_drone_launch_reservation(&mut self, token: u64, owner: i64, controller: i64) -> bool {
        self.drone_reservations.remove(&token).is_some_and(|r| r.owner == owner && r.controller == controller)
            && self.drone_ship_live(owner, controller)
    }
    pub(crate) fn cancel_drone_launch(&mut self, token: u64) { self.drone_reservations.remove(&token); }
    pub(crate) fn complete_drone_launch(&mut self, token: u64, owner: i64, controller: i64, mut entries: Vec<PreparedDrone>, effects: DroneEffects) -> Result<tokio::sync::oneshot::Receiver<()>, infinity_service::call::CallError> {
        let mut dirty = Vec::with_capacity(entries.len());
        for prepared in &mut entries {
            let id = prepared.ball.id;
            prepared.fit.replace_projections_for(infinity_dogma::Key::Ship, self.projections_on(controller), Some(self.projection_revision(controller)));
            prepared.fit.replace_projections_for(prepared.key, self.projections_on(id), Some(self.projection_revision(id)));
            for source in self.runtime_sources_anchored(controller, Some(owner)).into_iter()
                .filter(|source| source.source.producer != infinity_dogma::runtime::ABYSS_ENVIRONMENT_NAMESPACE)
                .chain(self.runtime_sources_anchored(id, None))
            {
                prepared.fit.dogma.replace_runtime_modifier_source(source);
            }
            let (health, changed) = prepared.condition.rebase_with_fit(&prepared.fit.dogma, prepared.key)?;
            prepared.ball.health = health;
            dirty.push(changed);
        }
        let valid = self.complete_drone_launch_reservation(token, owner, controller);
        for (prepared, changed) in entries.into_iter().zip(dirty) {
            let PreparedDrone { ball, spec, condition, fit, key, npc_ignored } = prepared;
            if self.drones.contains_key(&ball.id) { continue; }
            let id = ball.id;
            self.add_ship(ball);
            self.register_drone(id, spec, effects.clone(), valid.then_some(controller), valid.then_some(owner), false);
            if let Some(brain) = self.drones.get_mut(&id) { brain.npc_ignored = npc_ignored; }
            self.install_condition_with_key(id, condition.into_condition(), fit, key);
            crate::space::abyssal::receiver_enter(self, id);
            if changed {
                if let Some(generation) = self.combat_membership_generation(id) {
                    self.mark_condition_dirty(id, generation);
                }
            }
            self.queue_drone_announcement(id);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.queue_destiny_flush(tx);
        Ok(rx)
    }
    pub(crate) fn restore_drone(&mut self, prepared: PreparedDrone, effects: DroneEffects) {
        let PreparedDrone { ball, spec, condition, fit, key, npc_ignored } = prepared;
        let id = ball.id;
        if self.drones.contains_key(&id) { return; }
        self.insert(ball);
        self.register_drone(id, spec, effects, None, None, true);
        if let Some(brain) = self.drones.get_mut(&id) { brain.npc_ignored = npc_ignored; }
        self.install_condition_with_key(id, condition.into_condition(), fit, key);
        crate::space::abyssal::receiver_enter(self, id);
    }
    pub(crate) fn register_drone(&mut self, id: i64, spec: DroneSpec, effects: DroneEffects, controller: Option<i64>, controller_owner: Option<i64>, announced: bool) {
        let Some((owner, pos)) = self.ball(id).map(|b| (b.owner_id, b.pos)) else { return };
        if !self.bind_control(id, controller, controller_owner) { return; }
        let record = DroneRecord { id, order_generation: generation(), order: DroneOrder::Idle, target: None, state: DRONE_STATE_IDLE, spec, pending: None };
        self.snapshot_generation = self.snapshot_generation.checked_add(1).expect("snapshot generation exhausted");
        self.snapshot_positions.insert(id, (self.snapshot_generation, pos));
        if self.snapshot_due == 0 { self.snapshot_due = self.ms.saturating_add(infinity_config::game().space.position_snapshot_secs.saturating_mul(MILLISECONDS_PER_SECOND)); }
        self.drones.insert(id, DroneBrain { record, effects, lock_at: 0, locked: false, cycle_at: 0, end_at: None, combat_attempt: None, contact_queued: false, kinematics: None, announced, npc_ignored: owner != OWNER_UNOWNED && self.pilot_npc_ignored(owner), salvage: DroneSalvage::default() });
    }
    fn notify_drone(&self, id: i64) {
        if self.drones.get(&id).is_none_or(|b| !b.announced) { return; }
        let Some(d) = self.drone(id) else { return };
        // Uncontrolled balls stay visible without remaining in the client's control set.
        let args = match d.controller() {
            Some(_) => crate::services::effects::notify::drone_state(id,
                (d.owner() != OWNER_UNOWNED).then_some(d.owner()), d.controller(), d.state(), d.spec().type_id, d.controller_owner(), d.target()),
            None => crate::services::effects::notify::drone_state(id, None, None, DRONE_STATE_IDLE, d.spec().type_id, None, None),
        };
        self.notify_pilot(d.owner(), "OnDroneStateChange", args);
    }
    pub(in crate::space) fn announce_drone(&mut self, id: i64) {
        let Some(brain) = self.drones.get_mut(&id) else { return };
        brain.announced = true;
        self.notify_drone(id);
    }
    pub(in crate::space) fn drone_state_rows(&self, ego: i64) -> Vec<Value> {
        let owner = self.ball(ego).and_then(|b| b.char_id);
        // Only controlled drones enter the client's control set; owned but
        // uncontrolled balls stay physical reconnect candidates.
        self.drones().filter(|d| d.owner() != OWNER_UNOWNED && d.controller().is_some() && (owner == Some(d.owner()) || d.controller() == Some(ego))).map(|d| infinity_service::values::keyval([
            ("droneID", Value::Int(d.id())), ("ownerID", Value::Int(d.owner())),
            ("controllerID", d.controller().map_or(Value::None, Value::Int)), ("activityState", Value::Int(i64::from(d.state()))),
            ("typeID", Value::Int(i64::from(d.spec().type_id))), ("controllerOwnerID", d.controller_owner().map_or(Value::None, Value::Int)),
            ("targetID", d.target().map_or(Value::None, Value::Int)),
        ])).collect()
    }
    pub(crate) fn drone_current(&self, id: i64, generation: u64) -> bool {
        self.drones.get(&id).is_some_and(|b| b.record.order_generation == generation) && self.contains(id)
    }
    pub(crate) fn drone_valid(&self, id: i64, target: i64, generation: u64) -> bool {
        let Some(b) = self.drones.get(&id) else { return false };
        let Some(controller) = self.controlled_craft.get(&id).and_then(|control| control.controller) else { return false };
        let d = &b.record;
        let Some(owner) = self.craft_owner(id) else { return false };
        if !self.drone_current(id, generation) || !b.locked || d.pending.is_some() || d.target != Some(target) || !self.drone_ship_live(owner, controller)
            || crate::services::combat::jamming::is_jammed(id, self.ms) || crate::services::combat::jamming::is_jammed(controller, self.ms) { return false; }
        self.ball(id).zip(self.ball(controller)).zip(self.ball(target)).is_some_and(|((drone, ship), victim)|
            targeting::target_visible(victim)
            && Self::control_gap(d.order, dist(ship.position_at(self.ms), victim.position_at(self.ms)), &ship, &victim) <= d.spec.control_range
            && (d.spec.max_target_range == 0.0 || dist(drone.position_at(self.ms), victim.position_at(self.ms)) <= d.spec.max_target_range))
    }
    pub(crate) fn drone_order(&mut self, id: i64, owner: i64, controller: i64, order: DroneOrder) -> bool {
        let Some(d) = self.drone(id) else { return false };
        if self.controlled_craft.get(&id).is_some_and(|control| control.contact_token().is_some()) || d.owner() != owner || !self.drone_ship_live(owner, controller) || (d.controller() != Some(controller) && !(order == DroneOrder::ReturnBay && d.controller().is_none())) { return false; }
        // Committed cargo turns a salvage order into a delivery first; the
        // target lock, range and group gates apply to real work only.
        let carried = self.drones[&id].salvage.carried;
        if let DroneOrder::Engage(target) | DroneOrder::Mine(target) | DroneOrder::Salvage(Some(target)) = order {
            if !(carried && matches!(order, DroneOrder::Salvage(_))) {
                if crate::services::combat::jamming::is_jammed(id, self.ms) || crate::services::combat::jamming::is_jammed(controller, self.ms) { return false; }
                let Some((ship, victim)) = self.ball(controller).zip(self.ball(target)) else { return false; };
                if !targeting::target_visible(victim) || !d.spec().control_range.is_finite()
                    || Self::control_gap(order, dist(ship.position_at(self.ms), victim.position_at(self.ms)), &ship, &victim) > d.spec().control_range { return false; }
                if matches!(order, DroneOrder::Salvage(_)) && self.sde().and_then(|sde| sde.types.get(victim.type_id)).and_then(|t| t.group_id) != Some(GROUP_WRECK) { return false; }
            }
        }
        // The SDE effect decides admissible work: a salvager refuses every
        // other work order, every other drone refuses salvage. This single
        // admission also covers the automatic-engagement caller.
        let salvager = matches!(d.spec().effect_id.and_then(|id| self.sde().and_then(|sde| registry::resolve(sde, id))).map(|effect| effect.kind), Some(EffectKind::Salvage));
        if salvager && matches!(order, DroneOrder::Engage(_) | DroneOrder::Mine(_) | DroneOrder::Assist(_) | DroneOrder::Guard(_)) { return false; }
        if !salvager && matches!(order, DroneOrder::Salvage(_)) { return false; }
        // A salvage order never reopens an unproven settlement.
        if self.drones[&id].salvage.unknown && matches!(order, DroneOrder::Salvage(_)) { return false; }
        if order == d.order() && matches!(order, DroneOrder::Engage(_)) { return true; }
        let control_range = d.spec().control_range;
        drop(d);
        let salvage_target = match order {
            DroneOrder::Salvage(Some(target)) => Some(target),
            DroneOrder::Salvage(None) if !carried => self.salvage_nearest(owner, controller, control_range),
            _ => None,
        };
        self.remove_projections_from(id);
        self.salvage_stop(id);
        let b = self.drones.get_mut(&id).unwrap();
        let old_order = b.record.order;
        b.salvage.auto = match order {
            DroneOrder::Salvage(None) => true,
            DroneOrder::Salvage(Some(_)) => b.salvage.auto,
            _ => false,
        };
        b.salvage.blocked = false;
        b.record.order_generation = generation();
        b.record.order = order;
        b.record.target = match order { DroneOrder::Engage(t) | DroneOrder::Mine(t) => Some(t), DroneOrder::Salvage(_) => salvage_target, DroneOrder::ReturnBay => Some(controller), _ => None };
        if order != DroneOrder::ReturnBay { b.record.pending = None; }
        b.record.state = match order {
            DroneOrder::ReturnBay | DroneOrder::ReturnHome => DRONE_STATE_DEPARTING,
            DroneOrder::Engage(_) | DroneOrder::Mine(_) => DRONE_STATE_APPROACHING,
            DroneOrder::Salvage(_) => if carried { DRONE_STATE_DEPARTING } else if salvage_target.is_some() { DRONE_STATE_APPROACHING } else { DRONE_STATE_IDLE },
            _ => DRONE_STATE_IDLE,
        };
        b.locked = false; b.lock_at = 0; b.cycle_at = 0; b.end_at = None; b.contact_queued = false;
        b.combat_attempt = None;
        let range = b.record.spec.optimal_range.max(0.0);
        if matches!(old_order, DroneOrder::Assist(_) | DroneOrder::Guard(_)) {
            self.notify_pilot(owner, "OnDroneActivityChange", crate::services::effects::notify::drone_activity(id, None, None));
        }
        if let DroneOrder::Assist(delegate) | DroneOrder::Guard(delegate) = order {
            self.notify_pilot(owner, "OnDroneActivityChange", crate::services::effects::notify::drone_activity(id, Some(delegate), Some(if matches!(order, DroneOrder::Assist(_)) { "assist" } else { "guard" })));
        }
        self.notify_drone(id);
        match order {
            DroneOrder::ReturnBay | DroneOrder::ReturnHome => self.drone_follow(id, controller, DRONE_SCOOP_RANGE),
            DroneOrder::Engage(target) => self.drone_pursuit(id, target),
            DroneOrder::Mine(target) => self.drone_follow(id, target, range),
            DroneOrder::Salvage(_) if carried => self.drone_follow(id, controller, DRONE_SCOOP_RANGE),
            DroneOrder::Salvage(_) => match salvage_target {
                Some(target) => self.drone_follow(id, target, range),
                None => self.drone_stop(id),
            },
            _ => self.drone_stop(id),
        }
        true
    }
    pub(super) fn drone_follow(&mut self, id: i64, target: i64, range: f64) {
        let Some(generation) = self.drones.get(&id).map(|b| b.record.order_generation) else { return };
        // Follow aims at its requested separation and can settle just outside it;
        // aim inside the action/contact boundary so the drone can actually enter it.
        let range = if range.is_finite() { (range * DRONE_APPROACH_RANGE_FACTOR).clamp(0.0, f32::MAX as f64) } else { 0.0 };
        self.command(id, move |ball, stamp, s| {
            if s.drones.get(&id).is_none_or(|b| b.record.order_generation != generation) { return Vec::new(); }
            let Some(target_ball) = s.ball(target) else { return Vec::new() };
            if !ball.follow_ball(target_ball, range as f32) { return Vec::new(); }
            ball.set_speed_fraction(1.0);
            vec![event(stamp, "FollowBall", vec![Value::Int(id), Value::Int(target), Value::Float(range)]), event(stamp, "SetSpeedFraction", vec![Value::Int(id), Value::Float(1.0)])]
        });
    }
    fn drone_stop(&mut self, id: i64) {
        let Some(generation) = self.drones.get(&id).map(|b| b.record.order_generation) else { return };
        self.command(id, move |b, stamp, s| {
            if s.drones.get(&id).is_none_or(|brain| brain.record.order_generation != generation) { return Vec::new(); }
            b.stop(); vec![event(stamp, "Stop", vec![Value::Int(id)])]
        });
    }
    pub(crate) fn drone_refresh(&mut self, id: i64, generation: u64, spec: DroneSpec, kinematics: crate::services::effects::propulsion::Kinematics, owner_projection: Option<(i64, u64)>) -> bool {
        if !self.drone_current(id, generation) { return false; }
        let brain = self.drones.get_mut(&id).unwrap();
        let changed = brain.kinematics != Some(kinematics);
        brain.kinematics = Some(kinematics);
        brain.record.spec = spec;
        if changed { self.queue_drone_kinematics(id, generation, self.projection_revision(id), owner_projection, kinematics); }
        if let Some(view) = self.drone(id) {
            if matches!(view.order(), DroneOrder::Engage(_) | DroneOrder::Assist(_) | DroneOrder::Guard(_)) {
                if let Some(target) = view.target() { self.drone_pursuit(id, target); }
            }
        }
        true
    }
    pub(in crate::space) fn invalidate_drone_kinematics(&mut self, id: i64, generation: u64) {
        if let Some(brain) = self.drones.get_mut(&id).filter(|b| b.record.order_generation == generation) {
            brain.kinematics = None;
        }
    }
    pub(crate) fn drone_idle(&mut self, id: i64, generation: u64) {
        if !self.drone_current(id, generation) { return; }
        self.remove_projections_from(id);
        self.salvage_stop(id);
        let b = self.drones.get_mut(&id).unwrap();
        b.salvage.auto = false; b.salvage.blocked = false;
        b.record.order_generation = self::generation(); b.record.order = DroneOrder::Idle; b.record.target = None; b.record.state = DRONE_STATE_IDLE; b.record.pending = None;
        b.locked = false; b.end_at = None; b.contact_queued = false;
        b.combat_attempt = None;
        self.notify_drone(id); self.drone_stop(id);
    }
    pub(crate) fn drone_pending(&mut self, id: i64, generation: u64, pending: PendingMining) -> bool {
        if !self.drone_valid(id, pending.rock, generation)
            || !matches!(self.drones[&id].record.order, DroneOrder::Mine(target) if target == pending.rock) { return false; }
        let Some(controller) = self.controlled_craft.get(&id).and_then(|control| control.controller) else { return false };
        let b = self.drones.get_mut(&id).unwrap(); b.record.pending = Some(pending); b.contact_queued = false; b.end_at = None; b.locked = false; b.lock_at = 0;
        self.drone_follow(id, controller, DRONE_SCOOP_RANGE); true
    }
    pub(crate) fn drone_abandoned(&mut self, id: i64) {
        let Some(d) = self.drone(id) else { return };
        let (owner, type_id) = (d.owner(), d.spec().type_id);
        self.remove_projections_from(id);
        crate::services::combat::jamming::clear(self, id);
        self.salvage_stop(id);
        let b = self.drones.get_mut(&id).unwrap();
        b.record.order_generation = generation(); b.record.order = DroneOrder::Idle; b.record.target = None; b.record.pending = None; b.record.state = DRONE_STATE_IDLE; b.locked = false;
        b.salvage.auto = false;
        b.combat_attempt = None;
        b.npc_ignored = false;
        // The final own-fit delta must reach the old owner before the state
        // change unloads the drone client-side, so the real owner stays on
        // the ball until that publication completes.
        let publication = self.prepare_fit_publication(id, Some(FitDeltaSources::Current));
        // The owner's ship and character domain detach; the drone keeps its own
        // node, overrides, condition and incoming projections.
        if let Some(record) = self.actor_combat.get_mut(&id) {
            record.fit.strip_to_own_drone(id);
            record.fit_revision = record.fit_revision.saturating_add(1);
        }
        self.rebase_fitted_outputs(id);
        if let Some((_, _, Some(receipt))) = publication { self.finish_fit_delta(receipt, None); }
        self.set_ball_owner(id, OWNER_UNOWNED);
        self.lose_control(id);
        self.notify_pilot(owner, "OnDroneStateChange", crate::services::effects::notify::drone_state(id, None, None, DRONE_STATE_IDLE, type_id, None, None));
        self.notify_pilot(owner, "OnDroneActivityChange", crate::services::effects::notify::drone_activity(id, None, None));
        self.drone_stop(id);
    }
    pub(crate) fn drone_controller_lost(&mut self, controller: i64) {
        self.clear_drone_aggressors(controller);
        let ids: Vec<_> = self.drones().filter(|d| d.controller() == Some(controller) || (d.order() == DroneOrder::ReturnBay && d.target() == Some(controller))).map(|d| d.id()).collect();
        for id in ids {
            self.remove_projections_from(id);
            self.salvage_stop(id);
            let claimed = self.controlled_craft.get(&id).is_some_and(|control| control.contact_token().is_some());
            let b = self.drones.get_mut(&id).unwrap();
            b.salvage.auto = false;
            b.record.order_generation = generation(); b.record.order = DroneOrder::Idle; b.record.target = None; b.record.state = DRONE_STATE_IDLE; b.locked = false; b.end_at = None; b.contact_queued = false;
            b.combat_attempt = None;
            if !claimed { b.record.pending = None; }
            self.lose_control(id);
            // The deletion projection emits the client's own control-lost event.
            self.notify_drone(id);
            let owner = self.craft_owner(id).unwrap_or(OWNER_UNOWNED);
            self.notify_pilot(owner, "OnDroneActivityChange", crate::services::effects::notify::drone_activity(id, None, None));
            self.drone_stop(id);
        }
    }
    pub(crate) fn drone_jammed(&mut self, source: i64) {
        let ids: Vec<_> = self.drones().filter(|d| d.id() == source || d.controller() == Some(source)).map(|d| d.id()).collect();
        for id in ids {
            self.remove_projections_from(id);
            let salvaging = self.drones.get(&id).is_some_and(|b| matches!(b.record.order, DroneOrder::Salvage(_)));
            if salvaging { self.salvage_stop(id); }
            let b = self.drones.get_mut(&id).unwrap();
            if b.record.pending.is_none() && b.record.target.is_some() && (b.locked || b.lock_at != 0) {
                b.record.order_generation = generation();
                b.locked = false;
                b.lock_at = 0;
                b.end_at = None;
                b.combat_attempt = None;
            }
        }
    }
    pub(in crate::space) fn drone_removed(&mut self, id: i64) {
        self.remove_drone_aggressor(id);
        let owner = self.craft_owner(id);
        let type_id = self.drones.get(&id).map(|brain| brain.record.spec.type_id);
        self.remove_control(id);
        if let Some(b) = self.drones.remove(&id) {
            if let Some(fx) = b.salvage.fx {
                fx.store(true, Ordering::Relaxed);
                self.retire_fx_activation(ProjectionSource::Module(id), &fx);
            }
            if let Some(owner) = owner {
                self.notify_pilot(owner, "OnDroneStateChange", crate::services::effects::notify::drone_state(id, None, None, DRONE_STATE_IDLE, type_id.unwrap_or(b.record.spec.type_id), None, None));
            }
        }
    }
    pub(crate) fn drone_attack(&mut self, attacker: i64, target: i64) {
        self.record_drone_aggressor(attacker, target);
        let delegated: Vec<_> = self.drones().filter_map(|d| {
            let delegate = match d.order() { DroneOrder::Assist(c) if self.pilot_ball(c).is_some_and(|b| b.id == attacker) => Some((c, target)), DroneOrder::Guard(c) if self.pilot_ball(c).is_some_and(|b| b.id == target) => Some((c, attacker)), _ => None }?;
            Some((d.id(), delegate.1))
        }).collect();
        for (id, victim) in delegated {
            let Some(d) = self.drone(id) else { continue };
            let Some(ship) = d.controller() else { continue };
            if !self.drone_ship_live(d.owner(), ship) { continue; }
            let Some((owner_ball, target_ball)) = self.ball(ship).zip(self.ball(victim)) else { continue };
            if !targeting::target_visible(target_ball) || dist(owner_ball.position_at(self.ms), target_ball.position_at(self.ms)) > d.spec().control_range { continue; }
            if d.target() == Some(victim) { continue; }
            self.remove_projections_from(id);
            let b = self.drones.get_mut(&id).unwrap(); b.record.order_generation = generation(); b.record.target = Some(victim); b.record.state = DRONE_STATE_APPROACHING; b.locked = false; b.lock_at = 0; b.end_at = None;
            b.combat_attempt = None;
            self.notify_drone(id); self.drone_pursuit(id, victim);
        }
    }
    pub(in crate::space) fn think_drones(&mut self) {
        self.think_automatic_drones();
        let mut ids = std::mem::take(&mut self.due_drones);
        ids.extend(self.drones.keys().copied());
        for &id in &ids { self.think_drone(id); }
        ids.clear();
        self.due_drones = ids;
    }
    fn think_drone(&mut self, id: i64) {
        let Some(view) = self.drone(id) else { return };
        let owner = view.owner();
        let order = view.order();
        let work_target = view.target();
        let generation = view.order_generation();
        let pending = view.pending().is_some();
        let spec = view.spec().clone();
        let Some(controller) = view.controller().or_else(|| (order == DroneOrder::ReturnBay).then_some(work_target).flatten()) else { return };
        drop(view);
        if self.ball(controller).is_none_or(|b| b.char_id != Some(owner) || b.mode == MODE_WARP) {
            self.drone_controller_lost(controller); return;
        }
        if !self.drone_ship_live(owner, controller) { self.drone_jammed(controller); return; }
        let salvager = matches!(order, DroneOrder::Salvage(_));
        let (carried, blocked) = self.drones.get(&id).map(|b| (
            b.salvage.carried && matches!(order, DroneOrder::Salvage(_) | DroneOrder::ReturnHome | DroneOrder::ReturnBay),
            b.salvage.blocked,
        )).unwrap_or_default();
        if blocked { return; }
        if pending || carried || matches!(order, DroneOrder::ReturnBay | DroneOrder::ReturnHome) {
            let Some((me, ship)) = self.sampled_ball(id).zip(self.sampled_ball(controller)) else { return };
            if dist(me.pos, ship.pos) - f64::from(me.radius) - f64::from(ship.radius) > DRONE_SCOOP_RANGE { return; }
            if order == DroneOrder::ReturnHome && !pending && !carried {
                self.drone_idle(id, generation);
                let orbit = spec.orbit_range.max(0.0);
                let Some(generation) = self.drones.get(&id).map(|b| b.record.order_generation) else { return };
                self.command(id, move |ball, stamp, s| {
                    if s.drones.get(&id).is_none_or(|b| b.record.order_generation != generation) { return Vec::new(); }
                    let Some(ship) = s.ball(controller) else { return Vec::new() };
                    if !ball.orbit(ship, orbit as f32) { return Vec::new(); }
                    ball.set_speed_fraction(1.0);
                    vec![event(stamp, "Orbit", vec![Value::Int(id), Value::Int(controller), Value::Float(orbit)]),
                        event(stamp, "SetSpeedFraction", vec![Value::Int(id), Value::Float(1.0)])]
                });
                return;
            }
            let returning = order == DroneOrder::ReturnBay;
            let queued = self.drones.get(&id).is_some_and(|brain| brain.contact_queued);
            if !queued {
                let effects = self.drones.get(&id).map(|brain| brain.effects.clone());
                let Some(snapshot) = self.drone_snapshot(id) else { return };
                self.drones.get_mut(&id).unwrap().contact_queued = true;
                if self.effect_jobs.is_some() { self.effect_staging.push(npc::EffectJob::Drone { effects: effects.expect("drone brain"), action: DroneAction::Contact { drone: snapshot, return_to_bay: returning, carried } }); }
            }
            return;
        }
        if salvager { self.think_salvage(id); return; }
        let Some(target) = work_target else { return };
        let jammed = crate::services::combat::jamming::is_jammed(id, self.ms) || crate::services::combat::jamming::is_jammed(controller, self.ms);
        let Some((me, victim, ship)) = self.sampled_ball(id).zip(self.sampled_ball(target)).zip(self.sampled_ball(controller)).map(|((a,b),c)| (a,b,c)) else { self.drone_idle(id, generation); return };
        if jammed || !targeting::target_visible(&victim) || dist(ship.pos, victim.pos) > spec.control_range || (spec.max_target_range != 0.0 && dist(me.pos, victim.pos) > spec.max_target_range) {
            self.remove_projections_from(id);
            let b = self.drones.get_mut(&id).unwrap();
            if b.locked || b.lock_at != 0 { b.record.order_generation = self::generation(); }
            b.combat_attempt = None;
            b.locked = false; b.lock_at = 0; b.end_at = None; return;
        }
        if matches!(order, DroneOrder::Engage(_) | DroneOrder::Assist(_) | DroneOrder::Guard(_)) {
            self.drone_pursuit(id, target);
        }
        if dist(me.pos, victim.pos) - f64::from(me.radius) - f64::from(victim.radius) > spec.optimal_range.max(0.0) {
            self.drones.get_mut(&id).unwrap().combat_attempt = None;
            return;
        }
        let state = if matches!(order, DroneOrder::Mine(_)) { DRONE_STATE_MINING } else { DRONE_STATE_COMBAT };
        self.drone_run_cycle(id, &spec, target, &victim, state);
    }
    /// Salvage work cycle: approach the wreck inside effect range, lock, then
    /// run Begin/End phases. An in-flight settlement pauses phase queueing;
    /// a lost or invalid wreck is an event boundary that retargets or idles.
    fn think_salvage(&mut self, id: i64) {
        let Some(view) = self.drone(id) else { return };
        let Some(controller) = view.controller() else { return };
        let work_target = view.target();
        let generation = view.order_generation();
        let order = view.order();
        let spec = view.spec().clone();
        drop(view);
        if self.drones.get(&id).is_none_or(|b| b.salvage.in_flight || b.salvage.unknown) { return; }
        let Some(target) = work_target else { return };
        let Some((me, victim, ship)) = self.sampled_ball(id).zip(self.sampled_ball(target)).zip(self.sampled_ball(controller)).map(|((a, b), c)| (a, b, c)) else {
            self.salvage_boundary(id, generation);
            return;
        };
        let wreck = self.sde().and_then(|sde| sde.types.get(victim.type_id)).and_then(|t| t.group_id) == Some(GROUP_WRECK);
        if !wreck || !targeting::target_visible(&victim) {
            self.salvage_boundary(id, generation);
            return;
        }
        let jammed = crate::services::combat::jamming::is_jammed(id, self.ms) || crate::services::combat::jamming::is_jammed(controller, self.ms);
        if jammed || Self::control_gap(order, dist(ship.pos, victim.pos), &ship, &victim) > spec.control_range || (spec.max_target_range != 0.0 && dist(me.pos, victim.pos) > spec.max_target_range) {
            self.remove_projections_from(id);
            self.salvage_stop(id);
            let b = self.drones.get_mut(&id).unwrap();
            if b.locked || b.lock_at != 0 { b.record.order_generation = self::generation(); }
            b.combat_attempt = None;
            b.locked = false; b.lock_at = 0; b.end_at = None;
            return;
        }
        if dist(me.pos, victim.pos) - f64::from(me.radius) - f64::from(victim.radius) > spec.optimal_range.max(0.0) {
            self.salvage_stop(id);
            self.drones.get_mut(&id).unwrap().combat_attempt = None;
            return;
        }
        self.drone_run_cycle(id, &spec, target, &victim, DRONE_STATE_SALVAGING);
        // The work's effect starts only once the drone really works the wreck;
        // repeat calls are a no-op until the work or its target changes.
        if self.drones.get(&id).is_some_and(|b| b.locked) { self.salvage_begin(id, target); }
    }
    /// The shared lock-and-cycle tail for a drone holding one action target:
    /// scan-resolution lock first, then Begin/End effect phases on the worker.
    fn drone_run_cycle(&mut self, id: i64, spec: &DroneSpec, target: i64, victim: &Ball, state: i32) {
        let signature = victim.signature_radius.or_else(|| self.projection_sde.as_ref()
            .and_then(|sde| sde.types.get(victim.type_id))
            .and_then(|data| data.attribute(ATTR_SIGNATURE_RADIUS))).unwrap_or(f64::from(victim.radius));
        let b = self.drones.get_mut(&id).unwrap();
        if !b.locked {
            if b.lock_at == 0 { b.lock_at = self.ms.saturating_add(if spec.scan_resolution == 0.0 { 0 } else { lock_time_ms(spec.scan_resolution, signature) as i64 }); }
            if self.ms < b.lock_at { return; }
            b.locked = true; b.cycle_at = self.ms;
        }
        if !spec.duration_ms.is_finite() || spec.duration_ms < 1.0 { return; }
        let duration = spec.duration_ms;
        let end_due = self.drones.get(&id).and_then(|brain| brain.end_at).is_some_and(|end| self.ms >= end);
        if end_due {
            let effects = self.drones.get(&id).map(|brain| brain.effects.clone());
            self.drones.get_mut(&id).unwrap().end_at = None;
            let snapshot = self.drone_snapshot(id);
            if self.effect_jobs.is_some() {
                if let Some(drone) = snapshot { self.effect_staging.push(npc::EffectJob::Drone { effects: effects.expect("drone brain"), action: DroneAction::Cycle { drone, target, phase: DronePhase::End } }); }
            }
        }
        let due = self.ms >= self.drones[&id].cycle_at;
        let mut notice = false;
        if due {
            let effects = self.drones.get(&id).map(|brain| brain.effects.clone());
            {
                let b = self.drones.get_mut(&id).unwrap();
                if b.record.state != state { b.record.state = state; notice = true; }
                let deadline = self.ms.saturating_add(duration.min(i64::MAX as f64) as i64);
                b.cycle_at = deadline; b.end_at = Some(deadline);
            }
            let snapshot = self.drone_snapshot(id);
            if self.effect_jobs.is_some() {
                if let Some(drone) = snapshot { self.effect_staging.push(npc::EffectJob::Drone { effects: effects.expect("drone brain"), action: DroneAction::Cycle { drone, target, phase: DronePhase::Begin } }); }
            }
        }
        if notice { self.notify_drone(id); }
    }
}
