//! Actor-owned Clone Vat Bay facilities and installation invitations.
//!
//! Mirrors `eve/client/script/ui/services/clonejumpsvc.py` invitation notices
//! and `eve/client/script/ui/shared/shipconfig.py` range selection. Facility
//! numbers come from the resident fit; invitation fee, payee and lifetime come
//! from the content admission captured when the offer is stored. The actor
//! holds no clone inventory, wallet or cargo ledger. Persistent installation
//! and its Done notice stay with the later service transaction. The tactical
//! recloner is not a facility here.
use std::collections::HashMap;
use std::sync::{Arc, atomic::AtomicBool};

use marshal::Value;

use infinity_core::isk::IskAmount;
use crate::lua::content::{OwnedAdmission, PinnedPolicy};
use crate::space::{dist, System, MODE_WARP};
use crate::space::system::observers::BallToken;
use infinity_core::consts::{dogma::{ATTR_MAX_JUMP_CLONES, ATTR_MAX_OPERATIONAL_DISTANCE, EFFECT_CLONE_JUMP_ACCEPTING}, CATEGORY_SHIP};

/// One accepted module activation that publishes a live vat facility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FacilityGeneration {
    pub(crate) module: i64,
    pub(crate) serial: u64,
}

/// Effective facility facts read from the resident fit, not a second fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FacilityFacts {
    pub(crate) capacity: f64,
    pub(crate) range_m: f64,
    pub(crate) online: bool,
    pub(crate) active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase { Offered, Claimed }

/// Why a pending invitation can no longer be claimed or completed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CancelReason {
    Client, Expired, OutOfRange, HostLeft, TargetLeft, FacilityRetired, GenerationChanged,
}

/// The service's observed outcome of the installation transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Settlement { KnownRollback, Committed }

/// Quote and lifetime pinned when the offer was stored.
#[derive(Clone)]
pub(crate) struct PinnedQuote {
    policy: PinnedPolicy,
    fee: IskAmount,
    payee: crate::lua::content::clone_bays::Payee,
    deadline_ms: i64,
}
impl std::fmt::Debug for PinnedQuote {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("PinnedQuote")
            .field("namespace", &self.policy.namespace())
            .field("version", &self.policy.version())
            .field("fingerprint", &self.policy.fingerprint())
            .field("fee", &self.fee)
            .field("payee", &self.payee)
            .field("deadline_ms", &self.deadline_ms)
            .finish()
    }
}

impl PinnedQuote {
    fn capture(admission: &OwnedAdmission, now_ms: i64) -> Option<Self> {
        let policy = admission.policy().clone();
        let bays = policy.clone_bays()?;
        let ticks = bays.invitation_ticks();
        if ticks < 0 { return None; }
        Some(Self {
            fee: bays.installation_fee(), payee: bays.installation_payee(),
            deadline_ms: now_ms.saturating_add(ticks.saturating_div(10_000)),
            policy,
        })
    }
    pub(crate) fn fee(&self) -> IskAmount { self.fee }
    pub(crate) fn payee(&self) -> crate::lua::content::clone_bays::Payee { self.payee }
    pub(crate) fn deadline_ms(&self) -> i64 { self.deadline_ms }

    pub(crate) fn policy(&self) -> &PinnedPolicy { &self.policy }
}

/// Participants and incarnations frozen with one invitation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InvitationIdentity {
    pub(crate) id: u64,
    pub(crate) offerer: i64,
    pub(crate) target: i64,
    pub(crate) ship: i64,
    pub(crate) module: i64,
    pub(crate) facility: u64,
    pub(crate) offerer_ship: u64,
    pub(crate) target_ship: u64,
    pub(crate) offerer_session: usize,
    pub(crate) target_session: usize,
}

struct Invitation {
    identity: InvitationIdentity,
    quote: PinnedQuote,
    admission: Arc<OwnedAdmission>,
    phase: Phase,
    stamp: u64,
}

/// Finite actor admission for one claimed invitation.
///
/// The service owner retains this claim through native uncertainty. The actor
/// receives only a definitive outcome. A known rollback keeps the accepted
/// stamp, and the next claim advances it monotonically.
pub(crate) struct InstallationClaim {
    system: i64,
    /// Identity of the actor incarnation that minted this handle. A restarted
    /// actor allocates a new gate, so a handle from an earlier incarnation can
    /// never match this actor's reused invitation ids and counters.
    actor: Arc<tokio::sync::Mutex<()>>,
    identity: InvitationIdentity,
    quote: PinnedQuote,
    admission: Arc<OwnedAdmission>,
    /// Actor-local ownership stamp of the accepted claim. A new claim after a
    /// known rollback advances it; it never wraps or resets.
    stamp: u64,
}

impl InstallationClaim {
    pub(crate) fn identity(&self) -> InvitationIdentity { self.identity }
    pub(crate) fn quote(&self) -> &PinnedQuote { &self.quote }
    pub(crate) fn system(&self) -> i64 { self.system }
    /// The content admission captured for this exact offer. The last current
    /// claim and the invitation share it; terminal settlement releases it.
    pub(crate) fn admission(&self) -> &OwnedAdmission { &self.admission }
}

/// Where an accepted arrival capsule is placed beside the live carrier.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LandingAdmission {
    pub(crate) ship: i64,
    pub(crate) ship_generation: u64,
    pub(crate) facility: FacilityGeneration,
    pub(crate) position: [f64; 3],
    pub(crate) landing_meters: f64,
}

pub(super) struct Facility {
    ship: i64,
    module: i64,
    generation: Arc<AtomicBool>,
    serial: u64,
    ship_token: BallToken,
    pilot: i64,
    session: usize,
    ship_generation: u64,
    capacity: f64,
    range_m: f64,
}

pub(super) struct Bays {
    pub(super) facilities: HashMap<i64, Facility>,
    by_character: HashMap<i64, u64>,
    invitations: HashMap<u64, Invitation>,
    next_id: u64,
    serial: u64,
    scratch: Vec<u64>,
}

impl Default for Bays {
    fn default() -> Self {
        Self { facilities: HashMap::new(), by_character: HashMap::new(), invitations: HashMap::new(), next_id: 1, serial: 1, scratch: Vec::new() }
    }
}

impl System {
    /// Existing actor identity captured with a claim; None when the actor is
    /// not running under a supervisor gate.
    fn clone_bay_actor_gate(&self) -> Option<Arc<tokio::sync::Mutex<()>>> {
        self.snapshot_context.as_ref().map(|context| Arc::clone(&context.gate))
    }

    /// Whether this system is still the actor incarnation that minted a claim.
    fn clone_bay_actor_matches(&self, gate: &Arc<tokio::sync::Mutex<()>>) -> bool {
        self.snapshot_context.as_ref().is_some_and(|context| Arc::ptr_eq(&context.gate, gate))
    }

    /// Register an activation the lifecycle accepted. The same generation
    /// refreshes; a replacement receives a new serial. False when the fit
    /// facts no longer describe a live facility at this ship.
    pub(crate) fn publish_clone_vat(&mut self, ship: i64, module: i64, generation: Arc<AtomicBool>, facts: FacilityFacts) -> bool {
        if let Some(existing) = self.clone_bays.facilities.get(&ship) {
            if existing.module == module && Arc::ptr_eq(&existing.generation, &generation) {
                let serial = existing.serial;
                return self.refresh_clone_vat(ship, module, serial, facts);
            }
        }
        if !facts.online || !facts.active { return false; }
        let Some(ball) = self.ball(ship) else { return false };
        let Some(pilot) = ball.char_id else { return false };
        let Some(ship_token) = self.capture_ball(ship) else { return false };
        let Some(ship_generation) = self.persistent_generation(ship) else { return false };
        let Some(session) = session_ptr(self, pilot) else { return false };
        let serial = self.clone_bays.serial;
        let Some(next_serial) = serial.checked_add(1) else { return false };
        self.clone_bays.serial = next_serial;
        self.clone_bays.facilities.insert(ship, Facility {
            ship, module, generation, serial, ship_token, pilot, session, ship_generation,
            capacity: facts.capacity, range_m: facts.range_m,
        });
        if self.clone_bays.facilities.get(&ship).is_some_and(|facility| facility_live(self, facility)) { return true; }
        self.clone_bays.facilities.remove(&ship);
        false
    }



    /// Apply one resident-fit publication to the matching serial only.
    /// Returns false when this serial no longer owns the facility.
    pub(crate) fn refresh_clone_vat(&mut self, ship: i64, module: i64, serial: u64, facts: FacilityFacts) -> bool {
        let matches = self.clone_bays.facilities.get(&ship).is_some_and(|facility| facility.module == module && facility.serial == serial);
        if !matches { return false; }
        if !facts.online || !facts.active { return self.retire_clone_vat(ship, module, serial); }
        if let Some(facility) = self.clone_bays.facilities.get_mut(&ship) {
            facility.capacity = facts.capacity;
            facility.range_m = facts.range_m;
        }
        true
    }

    /// Retire one activation. A newer generation of the same module stays.
    pub(crate) fn retire_clone_vat(&mut self, ship: i64, module: i64, serial: u64) -> bool {
        let matches = self.clone_bays.facilities.get(&ship).is_some_and(|facility| facility.module == module && facility.serial == serial);
        if !matches { return false; }
        self.clone_bays.facilities.remove(&ship);
        self.cancel_where(|invitation| invitation.identity.ship == ship && invitation.identity.module == module && invitation.identity.facility == serial, CancelReason::FacilityRetired);
        true
    }

    /// Retire the facility only when its activation is this generation.
    pub(crate) fn retire_clone_vat_generation(&mut self, ship: i64, module: i64, generation: &Arc<AtomicBool>) -> bool {
        let Some(serial) = self.clone_bays.facilities.get(&ship).filter(|facility|
            facility.module == module && Arc::ptr_eq(&facility.generation, generation)).map(|facility| facility.serial) else { return false };
        self.retire_clone_vat(ship, module, serial)
    }

    pub(in crate::space) fn clone_vat_publication(&self, ship: i64, fit: &crate::services::fit::Fit) -> Option<(i64, u64, FacilityFacts)> {
        let facility = self.clone_bays.facilities.get(&ship)?;
        let (module, serial) = (facility.module, facility.serial);
        Some((module, serial, facility_facts(&fit.dogma, module).unwrap_or(FacilityFacts { capacity: 0.0, range_m: 0.0, online: false, active: false })))
    }

    pub(in crate::space) fn apply_clone_vat_publication(&mut self, ship: i64, module: i64, serial: u64, facts: FacilityFacts) {
        if !facts.online || !facts.active { self.retire_clone_vat(ship, module, serial); }
        else { self.refresh_clone_vat(ship, module, serial, facts); }
    }



    /// Retire whichever ship still publishes this exact activation.
    pub(crate) fn retire_clone_vat_module(&mut self, module: i64, generation: &Arc<AtomicBool>) -> bool {
        let Some((ship, serial)) = self.clone_bays.facilities.iter().find_map(|(&ship, facility)| {
            (facility.module == module && Arc::ptr_eq(&facility.generation, generation)).then_some((ship, facility.serial))
        }) else { return false };
        self.retire_clone_vat(ship, module, serial)
    }

    /// Store one pending invitation and keep its owned content admission.
    pub(crate) fn offer_clone_installation(&mut self, offerer: i64, target: i64, admission: OwnedAdmission) -> Result<PinnedQuote, (OwnedAdmission, &'static str)> {
        if offerer == target || self.clone_bays.by_character.contains_key(&offerer) || self.clone_bays.by_character.contains_key(&target) {
            return Err((admission, "invitation unavailable"));
        }
        let Some(host) = self.pilot_ball(offerer).map(|ball| ball.id) else { return Err((admission, "host unavailable")); };
        let Some(facility) = self.clone_bays.facilities.get(&host).filter(|facility| facility.pilot == offerer && facility_live(self, facility)) else {
            return Err((admission, "facility inactive"));
        };
        let (module, serial, range_m, offerer_ship, offerer_session) = (facility.module, facility.serial, facility.range_m, facility.ship_generation, facility.session);
        let Some(guest) = eligible_guest(self, target, host).filter(|&guest| within_range(self, host, guest, range_m)) else {
            return Err((admission, "target unavailable"));
        };
        // The offer binds real incarnations only: a guest without its own
        // persistent membership generation or live session is never stored
        // with a fake zero identity.
        let (Some(target_ship), Some(target_session)) = (self.persistent_generation(guest), session_ptr(self, target).filter(|&session| session != 0)) else {
            return Err((admission, "target unavailable"));
        };
        let Some(quote) = PinnedQuote::capture(&admission, self.now_ms()) else { return Err((admission, "content unavailable")); };
        let id = self.clone_bays.next_id;
        let Some(next_id) = id.checked_add(1) else { return Err((admission, "invitation unavailable")) };
        self.clone_bays.next_id = next_id;
        let identity = InvitationIdentity {
            id, offerer, target, ship: host, module, facility: serial, offerer_ship,
            target_ship,
            offerer_session, target_session,
        };
        self.clone_bays.by_character.insert(offerer, id);
        self.clone_bays.by_character.insert(target, id);
        self.clone_bays.invitations.insert(id, Invitation { identity, quote: quote.clone(), admission: Arc::new(admission), phase: Phase::Offered, stamp: 0 });
        let deadline = quote.deadline_ms();
        self.schedule_at(deadline, move |system| system.expire_clone_invitation(id));
        self.notify_pilot(target, "OnShipJumpCloneInstallationOffered", notice_args(offerer, target, host));
        Ok(quote)
    }

    /// Claim the target's one offered invitation. Cancel after this returns
    /// cannot remove the accepted claim. The accepted stamp is monotonically
    /// raised and never reused; an exhausted counter refuses the claim instead
    /// of reissuing authority an old handle still names.
    pub(crate) fn claim_clone_installation(&mut self, target: i64) -> Result<InstallationClaim, &'static str> {
        let Some(actor) = self.clone_bay_actor_gate() else { return Err("actor unavailable") };
        let now = self.now_ms();
        let id = *self.clone_bays.by_character.get(&target).ok_or("invitation absent")?;
        self.revalidate_invitation(id);
        let overdue = self.clone_bays.invitations.get(&id).is_some_and(|invitation| invitation.identity.target == target && invitation.phase == Phase::Offered && now >= invitation.quote.deadline_ms());
        if overdue { self.finish_invitation(id, CancelReason::Expired); return Err("invitation expired"); }
        if let Some(reason) = self.acceptance_reason(id) { self.finish_invitation(id, reason); return Err("invitation unavailable"); }
        let Some(invitation) = self.clone_bays.invitations.get_mut(&id) else { return Err("invitation absent") };
        if invitation.identity.target != target || invitation.phase != Phase::Offered { return Err("invitation absent"); }
        let Some(stamp) = invitation.stamp.checked_add(1) else { return Err("invitation unavailable") };
        invitation.phase = Phase::Claimed;
        invitation.stamp = stamp;
        Ok(InstallationClaim { system: self.id, actor, identity: invitation.identity, quote: invitation.quote.clone(), admission: invitation.admission.clone(), stamp })
    }

    /// Settle one claimed identity from inside the actor. The exact actor,
    /// identity and stamp consume the claim; anything else returns it.
    pub(crate) fn settle_clone_installation(&mut self, claim: InstallationClaim, outcome: Settlement) -> Result<(), InstallationClaim> {
        if claim.system != self.id || !self.clone_bay_actor_matches(&claim.actor) || !self.settle_clone_claim(claim.identity, claim.stamp, outcome) {
            return Err(claim);
        }
        Ok(())
    }


    /// Cancel one offered participation. A second or claimed cancel is silent.
    pub(crate) fn cancel_clone_installation(&mut self, character: i64) -> bool {
        let Some(&id) = self.clone_bays.by_character.get(&character) else { return false };
        let offered = self.clone_bays.invitations.get(&id).is_some_and(|invitation| invitation.phase == Phase::Offered);
        if !offered { return false; }
        self.finish_invitation(id, CancelReason::Client)
    }

    /// The quote stored with a still-pending invitation, without entering Lua.
    pub(crate) fn pinned_clone_quote(&self, character: i64) -> Option<&PinnedQuote> {
        let id = *self.clone_bays.by_character.get(&character)?;
        Some(&self.clone_bays.invitations.get(&id)?.quote)
    }
    /// The content admission stored with this character's pending invitation.
    pub(crate) fn clone_installation_admission(&self, character: i64) -> Option<std::sync::Arc<OwnedAdmission>> {
        let id = *self.clone_bays.by_character.get(&character)?;
        self.clone_bays.invitations.get(&id).map(|invitation| std::sync::Arc::clone(&invitation.admission))
    }


    /// Sample a landing point from the live carrier and the original meters.
    pub(crate) fn admit_clone_landing(&self, ship: i64, meters: f64) -> Option<LandingAdmission> {
        let facility = self.clone_bays.facilities.get(&ship)?;
        if !facility_live(self, facility) || !meters.is_finite() || meters < 0.0 { return None; }
        let (module, serial, ship_generation) = (facility.module, facility.serial, facility.ship_generation);
        let ball = self.sampled_ball(ship)?;
        if !ball.radius.is_finite() || ball.radius < 0.0 || ball.pos.iter().any(|value| !value.is_finite()) { return None; }
        // The landing offset itself must stay representable: an overflowing
        // sum is refused rather than persisted or clamped.
        let position = [ball.pos[0] + f64::from(ball.radius) + meters, ball.pos[1], ball.pos[2]];
        if position.iter().any(|value| !value.is_finite()) { return None; }
        Some(LandingAdmission {
            ship, ship_generation, facility: FacilityGeneration { module, serial },
            position, landing_meters: meters,
        })
    }

    pub(in crate::space) fn clone_vat_departure(&mut self, ship: i64) {
        // Fill the reusable buffer with every invitation this departure ends
        // (host participation or a guest whose ball left) before any mutable
        // step. Taking the warmed buffer out reuses its capacity on later
        // departures and keeps the immutable iteration from overlapping the
        // terminal writes; terminal notices are still emitted exactly once.
        let mut due = std::mem::take(&mut self.clone_bays.scratch);
        due.clear();
        for invitation in self.clone_bays.invitations.values() {
            let target_gone = self.pilot_ball(invitation.identity.target).is_some_and(|ball| ball.id == ship);
            if invitation.identity.ship == ship || target_gone {
                due.push(invitation.identity.id);
            }
        }
        let host = self.clone_bays.facilities.remove(&ship).is_some();
        let reason = if host { CancelReason::HostLeft } else { CancelReason::TargetLeft };
        for id in &due { self.finish_invitation(*id, reason); }
        self.clone_bays.scratch = due;
    }

    pub(in crate::space) fn tick_clone_invitations(&mut self, now_ms: i64) {
        if self.clone_bays.invitations.is_empty() { return; }
        self.clone_bays.scratch.clear();
        self.clone_bays.scratch.extend(self.clone_bays.invitations.keys().copied());
        let due = std::mem::take(&mut self.clone_bays.scratch);
        for id in &due {
            let expired = self.clone_bays.invitations.get(id).is_some_and(|invitation| invitation.phase == Phase::Offered && now_ms >= invitation.quote.deadline_ms());
            if expired { self.finish_invitation(*id, CancelReason::Expired); } else { self.revalidate_invitation(*id); }
        }
        self.clone_bays.scratch = due;
    }

    fn expire_clone_invitation(&mut self, id: u64) {
        let expired = self.clone_bays.invitations.get(&id).is_some_and(|invitation| invitation.phase == Phase::Offered && self.now_ms() >= invitation.quote.deadline_ms());
        if expired { self.finish_invitation(id, CancelReason::Expired); }
    }

    fn revalidate_invitation(&mut self, id: u64) {
        let Some(invitation) = self.clone_bays.invitations.get(&id) else { return };
        if invitation.phase != Phase::Offered { return; }
        if self.now_ms() >= invitation.quote.deadline_ms() { self.finish_invitation(id, CancelReason::Expired); return; }
        let identity = invitation.identity;
        if let Some(reason) = self.invalid_reason(&identity) { self.finish_invitation(id, reason); }
    }

    fn acceptance_reason(&self, id: u64) -> Option<CancelReason> {
        let invitation = self.clone_bays.invitations.get(&id)?;
        let identity = invitation.identity;
        if !eligible_guest(self, identity.target, identity.ship).is_some_and(|guest| within_range(self, identity.ship, guest, self.clone_bays.facilities.get(&identity.ship).map(|facility| facility.range_m).unwrap_or(0.0))) {
            return Some(CancelReason::TargetLeft);
        }
        self.invalid_reason(&identity)
    }

    fn invalid_reason(&self, identity: &InvitationIdentity) -> Option<CancelReason> {
        let Some(facility) = self.clone_bays.facilities.get(&identity.ship) else { return Some(CancelReason::HostLeft); };
        if facility.module != identity.module || facility.serial != identity.facility { return Some(CancelReason::FacilityRetired); }
        if !facility_live(self, facility) || facility.ship_generation != identity.offerer_ship || session_ptr(self, identity.offerer) != Some(identity.offerer_session) {
            return Some(CancelReason::GenerationChanged);
        }
        let Some(guest) = self.pilot_ball(identity.target) else { return Some(CancelReason::TargetLeft); };
        if self.persistent_generation(guest.id) != Some(identity.target_ship) || session_ptr(self, identity.target) != Some(identity.target_session) {
            return Some(CancelReason::GenerationChanged);
        }
        if !within_range(self, identity.ship, guest.id, facility.range_m) { Some(CancelReason::OutOfRange) } else { None }
    }

    fn finish_invitation(&mut self, id: u64, _reason: CancelReason) -> bool {
        let Some(invitation) = self.clone_bays.invitations.get(&id) else { return false };
        if invitation.phase != Phase::Offered { return false; }
        let identity = invitation.identity;
        self.clone_bays.by_character.remove(&identity.offerer);
        self.clone_bays.by_character.remove(&identity.target);
        self.clone_bays.invitations.remove(&id);
        let notice = notice_args(identity.offerer, identity.target, identity.ship);
        self.notify_pilot(identity.offerer, "OnShipJumpCloneInstallationCanceled", notice.clone());
        self.notify_pilot(identity.target, "OnShipJumpCloneInstallationCanceled", notice);
        true
    }

    fn cancel_where(&mut self, mut matches: impl FnMut(&Invitation) -> bool, reason: CancelReason) {
        self.clone_bays.scratch.clear();
        self.clone_bays.scratch.extend(self.clone_bays.invitations.values().filter(|invitation| invitation.phase == Phase::Offered && matches(invitation)).map(|invitation| invitation.identity.id));
        let due = std::mem::take(&mut self.clone_bays.scratch);
        for id in &due { self.finish_invitation(*id, reason); }
        self.clone_bays.scratch = due;
    }

    fn settle_clone_claim(&mut self, identity: InvitationIdentity, stamp: u64, outcome: Settlement) -> bool {
        {
            let Some(invitation) = self.clone_bays.invitations.get_mut(&identity.id) else { return false };
            if invitation.identity != identity || invitation.phase != Phase::Claimed || invitation.stamp != stamp { return false; }
            match outcome {
                // The known rollback returns to the offered phase and keeps the
                // accepted authority stamp; the next acceptance raises it, so an
                // old handle can never settle the successor.
                Settlement::KnownRollback => invitation.phase = Phase::Offered,
                Settlement::Committed => {}
            }
        }
        match outcome {
            Settlement::KnownRollback => { self.revalidate_invitation(identity.id); true }
            Settlement::Committed => {
                self.clone_bays.by_character.remove(&identity.offerer);
                self.clone_bays.by_character.remove(&identity.target);
                self.clone_bays.invitations.remove(&identity.id);
                true
            }
        }
    }
}

fn session_ptr(system: &System, character: i64) -> Option<usize> {
    system.pilot_binding(character).map(Arc::as_ptr).map(|ptr| ptr as usize)
}

fn facility_live(system: &System, facility: &Facility) -> bool {
    facility.session != 0
        && system.ball_token_current(facility.ship_token)
        && system.pilot_ball(facility.pilot).is_some_and(|ball| ball.id == facility.ship && ball.char_id == Some(facility.pilot) && ball.owner_id == facility.pilot)
        && system.persistent_generation(facility.ship) == Some(facility.ship_generation)
        && session_ptr(system, facility.pilot) == Some(facility.session)
        && system.ball(facility.ship).is_some_and(|ball| ball.mode != MODE_WARP && ball.cloak == 0)
}

fn eligible_guest(system: &System, character: i64, host: i64) -> Option<i64> {
    let ball = system.pilot_ball(character)?;
    if ball.id == host || system.is_npc(ball.id) { return None; }
    let category = system.sde().and_then(|sde| sde.types.get(ball.type_id)).and_then(|ty| ty.category_id);
    if category != Some(CATEGORY_SHIP) { return None; }
    Some(ball.id)
}

fn within_range(system: &System, host: i64, guest: i64, range_m: f64) -> bool {
    if !range_m.is_finite() || range_m < 0.0 { return false; }
    let Some((left, right)) = system.sampled_ball(host).zip(system.sampled_ball(guest)) else { return false };
    if left.mode == MODE_WARP || right.mode == MODE_WARP || left.cloak != 0 || right.cloak != 0 { return false; }
    if !left.radius.is_finite() || !right.radius.is_finite() || left.radius < 0.0 || right.radius < 0.0 { return false; }
    if left.pos.iter().chain(right.pos.iter()).any(|value| !value.is_finite()) { return false; }
    let gap = dist(left.pos, right.pos) - f64::from(left.radius) - f64::from(right.radius);
    gap.is_finite() && gap.max(0.0) <= range_m
}

/// One outer tuple consumed by the installation notices: offering character,
/// target character, ship and the reserved false flag.
pub(crate) fn notice_args(offerer: i64, target: i64, ship: i64) -> Vec<Value> {
    vec![Value::tuple([Value::Int(offerer), Value::Int(target), Value::Int(ship), Value::Bool(false)])]
}

/// `OnShipJumpCloneCacheInvalidated(ship, owner)`, separate from Done.
pub(crate) fn cache_args(ship: i64, owner: i64) -> Vec<Value> {
    vec![Value::Int(ship), Value::Int(owner)]
}

pub(crate) fn facility_facts(fit: &infinity_dogma::Evaluator, module: i64) -> Option<FacilityFacts> {
    let (online, active) = fit.module_state(module)?;
    let type_id = fit.source_type(infinity_dogma::Key::Module(module))?;
    if !fit.sde().types.effects(type_id).iter().any(|effect| effect.effect_id == EFFECT_CLONE_JUMP_ACCEPTING) { return None; }
    Some(FacilityFacts {
        capacity: fit.value(infinity_dogma::Key::Ship, ATTR_MAX_JUMP_CLONES),
        range_m: fit.value(infinity_dogma::Key::Ship, ATTR_MAX_OPERATIONAL_DISTANCE).max(0.0),
        online, active,
    })
}

#[cfg(all(test, feature = "tests-space"))]
#[path = "clone_bays/tests.rs"]
mod tests;
