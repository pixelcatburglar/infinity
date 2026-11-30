//! Actor-owned Tactical Capsuleer Recloner facilities and their finite death
//! selection facts.
//!
//! Mirrors the clone vat bay publication shape in `clone_bays.rs`: an accepted
//! activation of an effect 8093 module publishes one facility keyed by its
//! ship, refreshed or retired by the same activation generation. The facility
//! stores the resident fit's effective module fuel quantity (attribute 3104)
//! and ship fuel type (attribute 3105) so the lethal-time capture reads no fit
//! again. A piloted capsule that actually dies with an active mapper asks this
//! actor for the same-system live candidates, which are ordered by finite
//! squared centre distance and then stable ship and module IDs. The actor
//! holds no fuel, wallet, clone or medical authority: the loss transaction
//! revalidates every captured fact and settles the replacement. Damage or
//! protection for a recloner capsule is the separate arrival policy in
//! `space::recloner::protection`, never a cloak.

use std::collections::HashMap;
use std::sync::{atomic::AtomicBool, Arc};

use infinity_core::consts::{CATEGORY_SHIP, dogma::EFFECT_CLONE_RESPAWN_BAY};
use crate::space::system::observers::BallToken;
use crate::space::{System, MODE_WARP};

pub(crate) mod actions;

/// The synchronously checkable actor-side owner of one facility incarnation.
/// Created when the activation publishes; closed when the facility retires or
/// its carrier leaves the actor. A candidate decision registered against it is
/// vetoed on close; a closed incarnation refuses new registrations, so the
/// loss transaction sees carrier departure without an actor round trip.
#[derive(Debug)]
pub(crate) struct CarrierIncarnation {
    serial: u64,
    ship_generation: u64,
    dead: AtomicBool,
    candidates: std::sync::Mutex<Vec<std::sync::Weak<CandidateDecision>>>,
}
impl CarrierIncarnation {
    /// Bind `decision` while this exact incarnation is still live.
    pub(crate) fn register(&self, serial: u64, ship_generation: u64, decision: &Arc<CandidateDecision>) -> bool {
        let mut candidates = infinity_core::poison::lock_or_exit(self.candidates.lock());
        if self.dead.load(std::sync::atomic::Ordering::Acquire)
            || self.serial != serial || self.ship_generation != ship_generation { return false; }
        candidates.retain(|entry| entry.strong_count() > 0);
        candidates.push(Arc::downgrade(decision));
        true
    }
    /// Close admission and veto every registered unsealed candidate. Runs on
    /// facility retirement and carrier departure before the ordinary effects.
    fn close(&self) {
        self.dead.store(true, std::sync::atomic::Ordering::Release);
        let mut candidates = infinity_core::poison::lock_or_exit(self.candidates.lock());
        for candidate in candidates.drain(..).filter_map(|candidate| candidate.upgrade()) {
            candidate.veto();
        }
    }
}

/// One candidate's shared revocation versus settlement decision.
#[derive(Debug, Default)]
pub(crate) struct CandidateDecision(std::sync::atomic::AtomicU8);
impl CandidateDecision {
    pub(crate) fn veto(&self) {
        let _ = self.0.compare_exchange(0, 2, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire);
    }
    pub(crate) fn seal(&self) -> bool {
        self.0.compare_exchange(0, 1, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_ok()
    }
}

/// Effective facility facts read from the resident fit, not a second fit.
/// `fuel_quantity` and `fuel_type` are raw effective attribute values so the
/// loss transaction can distinguish malformed positive data from an ordinary
/// unavailable candidate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FacilityFacts {
    pub(crate) fuel_quantity: f64,
    pub(crate) fuel_type: f64,
    pub(crate) online: bool,
    pub(crate) active: bool,
}

/// One ordered lethal-time candidate. Every value is frozen at the lethal
/// actor turn; the loss transaction validates it against current durable and
/// live membership before use. `facility_serial` is the activation identity so
/// the transaction can reject a candidate whose activation was replaced.
/// `generation` and `incarnation` are the synchronously registerable owners of
/// the activation and the carrier incarnation.
#[derive(Clone, Debug)]
pub(crate) struct ReclonerCandidate {
    pub(crate) carrier: i64,
    pub(crate) module: i64,
    pub(crate) facility_serial: u64,
    pub(crate) pilot: i64,
    pub(crate) ship_generation: u64,
    pub(crate) generation: Arc<AtomicBool>,
    pub(crate) incarnation: Arc<CarrierIncarnation>,
    pub(crate) position: [f64; 3],
    pub(crate) fuel_quantity: f64,
    pub(crate) fuel_type: f64,
    pub(crate) distance_squared: f64,
}

/// The immutable lethal-time fact: the ordered live same-system candidates at
/// the instant a mapped capsule died. An empty list is a present fact (mapped
/// but nothing usable), distinct from `None` (no mapper or not a capsule).
#[derive(Clone, Debug)]
pub(crate) struct ReclonerAtDeath {
    pub(crate) candidates: Vec<ReclonerCandidate>,
    pub(crate) fuel_hold_order: [i32; 2],
    pub(crate) landing_meters: f64,
}

pub(super) struct Facility {
    ship: i64,
    module: i64,
    generation: Arc<AtomicBool>,
    incarnation: Arc<CarrierIncarnation>,
    serial: u64,
    ship_token: BallToken,
    pilot: i64,
    session: usize,
    ship_generation: u64,
    fuel_quantity: f64,
    fuel_type: f64,
}

/// Live facilities for one system actor; cleared with the actor.
#[derive(Default)]
pub(super) struct Recloners {
    pub(super) facilities: HashMap<i64, Facility>,
    arrivals: HashMap<i64, infinity_storage::dao::characters::clones::ArrivalRow>,
    serial: u64,
}

impl System {
    /// Install the committed arrival on the same actor turn as the capsule.
    /// The new incarnation never inherits stale lock or projection
    /// associations bound to a previous ball with this identity.
    pub(crate) fn install_recloner_arrival(&mut self, arrival: infinity_storage::dao::characters::clones::ArrivalRow) {
        if matches!(arrival.kind, infinity_storage::dao::characters::clones::ArrivalKind::Recloner { consumed: false, .. }) {
            crate::services::combat::targeting_charges::invalidate_incoming_locks(arrival.capsule_id);
            self.remove_projections_on_departure(arrival.capsule_id);
            self.recloners.arrivals.insert(arrival.capsule_id, arrival);
        } else {
            self.recloners.arrivals.remove(&arrival.capsule_id);
        }
    }

    /// Protection expires at the original absolute deadline.
    pub(crate) fn recloning_protected(&self, ship: i64, now: i64) -> bool {
        self.recloners.arrivals.get(&ship).is_some_and(|arrival| {
            matches!(arrival.kind, infinity_storage::dao::characters::clones::ArrivalKind::Recloner { protection_until, consumed: false, .. } if now < protection_until)
                && self.pilot_ball(arrival.character_id).is_some_and(|ball| ball.id == ship)
        })
    }
    fn publish_recloner_display(&mut self, ship: i64, module: i64, pilot: i64, generation: Arc<AtomicBool>, active: bool) {
        let Some(fleet_id) = crate::services::fleets::recloner::change(ship, module, pilot, self.id, generation, active) else { return };
        let world = self.world.clone();
        self.defer(async move {
            if let Some(world) = world.upgrade() { crate::services::fleets::recloner::refresh(&world, fleet_id); }
        });
    }


    /// Register an activation the lifecycle accepted. The same generation
    /// refreshes; a replacement receives a new serial. False when the fit
    /// facts no longer describe a live effect 8093 facility at this ship.
    pub(crate) fn publish_recloner(&mut self, ship: i64, module: i64, generation: Arc<AtomicBool>, facts: FacilityFacts) -> bool {
        if let Some(existing) = self.recloners.facilities.get(&ship) {
            if existing.module == module && Arc::ptr_eq(&existing.generation, &generation) {
                let serial = existing.serial;
                return self.refresh_recloner(ship, module, serial, facts);
            }
        }
        if let Some(old) = self.recloners.facilities.remove(&ship) {
            old.incarnation.close();
            self.publish_recloner_display(ship, old.module, old.pilot, old.generation, false);
        }
        if !facts.online || !facts.active { return false; }
        let Some(ball) = self.ball(ship) else { return false };
        let Some(pilot) = ball.char_id else { return false };
        let Some(ship_token) = self.capture_ball(ship) else { return false };
        let Some(ship_generation) = self.persistent_generation(ship) else { return false };
        let Some(session) = session_ptr(self, pilot) else { return false };
        let serial = self.recloners.serial;
        let Some(next_serial) = serial.checked_add(1) else { return false };
        self.recloners.serial = next_serial;
        self.recloners.facilities.insert(ship, Facility {
            ship, module, generation, serial, ship_token, pilot, session, ship_generation,
            incarnation: Arc::new(CarrierIncarnation { serial, ship_generation,
                dead: AtomicBool::new(false), candidates: std::sync::Mutex::new(Vec::new()) }),
            fuel_quantity: facts.fuel_quantity, fuel_type: facts.fuel_type,
        });
        if self.recloners.facilities.get(&ship).is_some_and(|facility| facility_live(self, facility)) {
            if let Some(facility) = self.recloners.facilities.get(&ship) {
                let generation = facility.generation.clone();
                self.publish_recloner_display(ship, module, pilot, generation, true);
            }
            return true;
        }
        if let Some(facility) = self.recloners.facilities.remove(&ship) { facility.incarnation.close(); }
        false
    }

    /// Apply one resident-fit publication to the matching serial only.
    pub(crate) fn refresh_recloner(&mut self, ship: i64, module: i64, serial: u64, facts: FacilityFacts) -> bool {
        let matches = self.recloners.facilities.get(&ship).is_some_and(|facility| facility.module == module && facility.serial == serial);
        if !matches { return false; }
        if !facts.online || !facts.active { return self.retire_recloner(ship, module, serial); }
        if let Some(facility) = self.recloners.facilities.get_mut(&ship) {
            facility.fuel_quantity = facts.fuel_quantity;
            facility.fuel_type = facts.fuel_type;
        }
        true
    }

    /// Retire one activation. A newer generation of the same module stays.
    /// The closed incarnation vetoes every registered unsealed candidate first.
    pub(crate) fn retire_recloner(&mut self, ship: i64, module: i64, serial: u64) -> bool {
        let matches = self.recloners.facilities.get(&ship).is_some_and(|facility| facility.module == module && facility.serial == serial);
        if !matches { return false; }
        if let Some(facility) = self.recloners.facilities.remove(&ship) {
            facility.incarnation.close();
            self.publish_recloner_display(ship, module, facility.pilot, facility.generation, false);
        }
        true
    }


    /// Retire the facility only when its activation is this generation.
    pub(crate) fn retire_recloner_generation(&mut self, ship: i64, module: i64, generation: &Arc<AtomicBool>) -> bool {
        let Some(serial) = self.recloners.facilities.get(&ship).filter(|facility|
            facility.module == module && Arc::ptr_eq(&facility.generation, generation)).map(|facility| facility.serial) else { return false };
        self.retire_recloner(ship, module, serial)
    }

    /// Retire whichever ship still publishes this exact activation.
    pub(crate) fn retire_recloner_module(&mut self, module: i64, generation: &Arc<AtomicBool>) -> bool {
        let Some((ship, serial)) = self.recloners.facilities.iter().find_map(|(&ship, facility)| {
            (facility.module == module && Arc::ptr_eq(&facility.generation, generation)).then_some((ship, facility.serial))
        }) else { return false };
        self.retire_recloner(ship, module, serial)
    }

    /// Retire a facility whose ship is leaving the actor.
    pub(in crate::space) fn recloner_departure(&mut self, ship: i64) {
        if let Some(facility) = self.recloners.facilities.remove(&ship) {
            facility.incarnation.close();
            self.publish_recloner_display(ship, facility.module, facility.pilot, facility.generation, false);
        }
        self.recloners.arrivals.remove(&ship);
    }

    /// The live facility's serial for a resident-fit refresh, with fresh facts.
    pub(in crate::space) fn recloner_publication(&self, ship: i64, fit: &crate::services::fit::Fit) -> Option<(i64, u64, FacilityFacts)> {
        let facility = self.recloners.facilities.get(&ship)?;
        let (module, serial) = (facility.module, facility.serial);
        Some((module, serial, facility_facts(&fit.dogma, module).unwrap_or(FacilityFacts { fuel_quantity: 0.0, fuel_type: 0.0, online: false, active: false })))
    }

    /// Apply a resident-fit publication to the matching serial only.
    pub(in crate::space) fn apply_recloner_publication(&mut self, ship: i64, module: i64, serial: u64, facts: FacilityFacts) {
        if !facts.online || !facts.active { self.retire_recloner(ship, module, serial); }
        else { self.refresh_recloner(ship, module, serial, facts); }
    }

    /// Retain only the original activation and ship incarnation that are still
    /// live members of the victim's fleet when loss settlement starts.
    pub(crate) fn revalidate_recloner_candidates(&self, pilot: i64, at: &mut ReclonerAtDeath) {
        let landing_meters = at.landing_meters;
        at.candidates.retain_mut(|candidate| {
            let Some(facility) = self.recloners.facilities.get(&candidate.carrier) else { return false };
            if facility.module != candidate.module || facility.serial != candidate.facility_serial
                || facility.ship_generation != candidate.ship_generation || facility.pilot != candidate.pilot
                || !facility_live(self, facility) || !crate::services::fleets::same_fleet(pilot, facility.pilot) { return false; }
            let Some(ball) = self.sampled_ball(candidate.carrier) else { return false };
            if !ball.radius.is_finite() || ball.radius < 0.0 { return false; }
            let position = [ball.pos[0] + f64::from(ball.radius) + landing_meters, ball.pos[1], ball.pos[2]];
            if position.iter().any(|value| !value.is_finite()) { return false; }
            candidate.position = position;
            candidate.fuel_quantity = facility.fuel_quantity;
            candidate.fuel_type = facility.fuel_type;
            candidate.generation = facility.generation.clone();
            candidate.incarnation = facility.incarnation.clone();
            true
        });
    }

    /// Capture the ordered live same-system same-fleet candidates at the lethal
    /// instant. `origin` is the dying capsule's sampled position for the
    /// distance order, `dead_pilot` the pilot whose live fleet membership
    /// bounds the set, and `landing_meters` the compiled Vat/recloner surface
    /// gap so each landing point uses the carrier's own sampled position and
    /// radius, never the victim's death position. The owned result is ordered
    /// by finite squared centre distance then stable ship and module IDs.
    pub(crate) fn recloner_candidates_at(&mut self, dead_pilot: i64, origin: [f64; 3], landing_meters: f64, fuel_hold_order: [i32; 2]) -> ReclonerAtDeath {
        let mut candidates = Vec::new();
        if !landing_meters.is_finite() || landing_meters < 0.0 { return ReclonerAtDeath { candidates, fuel_hold_order, landing_meters }; }
        for facility in self.recloners.facilities.values() {
            if !facility_live(self, facility) { continue; }
            if !crate::services::fleets::same_fleet(dead_pilot, facility.pilot) { continue; }
            let Some(ball) = self.sampled_ball(facility.ship) else { continue };
            if ball.pos.iter().chain(origin.iter()).any(|value| !value.is_finite()) { continue; }
            if !ball.radius.is_finite() || ball.radius < 0.0 { continue; }
            let (dx, dy, dz) = (ball.pos[0] - origin[0], ball.pos[1] - origin[1], ball.pos[2] - origin[2]);
            let distance_squared = dx * dx + dy * dy + dz * dz;
            if !distance_squared.is_finite() { continue; }
            let position = [ball.pos[0] + f64::from(ball.radius) + landing_meters, ball.pos[1], ball.pos[2]];
            if position.iter().any(|value| !value.is_finite()) { continue; }
            candidates.push(ReclonerCandidate {
                carrier: facility.ship, module: facility.module, facility_serial: facility.serial,
                pilot: facility.pilot, ship_generation: facility.ship_generation,
                generation: facility.generation.clone(), incarnation: facility.incarnation.clone(),
                position,
                fuel_quantity: facility.fuel_quantity, fuel_type: facility.fuel_type,
                distance_squared,
            });
        }
        candidates.sort_unstable_by(|left, right| {
            left.distance_squared.total_cmp(&right.distance_squared)
                .then(left.carrier.cmp(&right.carrier))
                .then(left.module.cmp(&right.module))
        });
        ReclonerAtDeath { candidates, fuel_hold_order, landing_meters }
    }
}

fn session_ptr(system: &System, character: i64) -> Option<usize> {
    system.pilot_binding(character).map(Arc::as_ptr).map(|ptr| ptr as usize)
}

fn facility_live(system: &System, facility: &Facility) -> bool {
    !facility.generation.load(std::sync::atomic::Ordering::Acquire) && facility.session != 0
        && crate::services::effects::lifecycle::activation_current(facility.module, facility.pilot, &facility.generation)
        && system.ball_token_current(facility.ship_token)
        && system.pilot_ball(facility.pilot).is_some_and(|ball| ball.id == facility.ship && ball.char_id == Some(facility.pilot) && ball.owner_id == facility.pilot)
        && system.persistent_generation(facility.ship) == Some(facility.ship_generation)
        && session_ptr(system, facility.pilot) == Some(facility.session)
        && system.ball(facility.ship).is_some_and(|ball| ball.mode != MODE_WARP && ball.cloak == 0)
}

/// Effective facility facts from the resident fit; `None` when the module is
/// not a live recloner bay on a ship-category hull. The module carries the bay
/// effect; the hull, not the module, is the ship category and the fuel type.
pub(crate) fn facility_facts(fit: &infinity_dogma::Evaluator, module: i64) -> Option<FacilityFacts> {
    let (online, active) = fit.module_state(module)?;
    let module_type = fit.source_type(infinity_dogma::Key::Module(module))?;
    if !fit.sde().types.effects(module_type).iter().any(|effect| effect.effect_id == EFFECT_CLONE_RESPAWN_BAY) { return None; }
    let hull_type = fit.source_type(infinity_dogma::Key::Ship)?;
    if fit.sde().types.get(hull_type).and_then(|ty| ty.category_id) != Some(CATEGORY_SHIP) { return None; }
    Some(FacilityFacts {
        fuel_quantity: fit.value(infinity_dogma::Key::Module(module), infinity_core::consts::dogma::recloner::ATTR_RECLONER_FUEL_QUANTITY),
        fuel_type: fit.value(infinity_dogma::Key::Ship, infinity_core::consts::dogma::recloner::ATTR_RECLONER_FUEL_TYPE),
        online, active,
    })
}
