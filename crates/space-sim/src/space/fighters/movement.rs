//! Exclusive fighter recovery contact in the owning system actor.
//! A claim is not a durable landing task or proof of placement.

use std::sync::Arc;
use infinity_core::consts::fighters::{FIGHTER_MIN_WARP_DISTANCE, FIGHTER_SCOOP_RANGE};
use marshal::Value;
use crate::space::{event, System};
use crate::space::combat::{CombatPhase, squadron::InstallIdentity};
use crate::space::controlled_craft::ControlSnapshot;
use crate::space::system::observers::BallToken;
use super::ParentFence;

/// A claim created only by a successful physical contact turn.
pub(crate) struct LandingContact {
    identity: Arc<InstallIdentity>,
    contact: u64,
    control: ControlSnapshot,
    ball: BallToken,
    installation: u64,
    parent: ParentFence,
}

/// Evidence that this exact actor claim was released, not a native transaction result.
pub(crate) struct ReleasedLandingContact {
    ball: BallToken,
    installation: u64,
    membership: u64,
    contact: u64,
}

impl ReleasedLandingContact {
    pub(crate) fn matches(&self, claim: &LandingContact) -> bool {
        self.ball == claim.ball && self.installation == claim.installation
            && self.membership == claim.control.membership && self.contact == claim.contact
    }
}

impl LandingContact {
    /// Read-only views the durable Start transaction and its abort need.
    /// The claim itself stays owned; these never mint a second authority.
    pub(crate) fn identity(&self) -> &InstallIdentity { self.identity.as_ref() }
    pub(crate) fn contact(&self) -> u64 { self.contact }
    pub(crate) fn parent_ship(&self) -> i64 { self.parent.parent }
    pub(crate) fn system(&self) -> i64 { self.identity.system }

    /// Release only the original live actor claim, never a replacement occupant.
    pub(crate) fn release(&self, system: &mut System) -> Option<ReleasedLandingContact> {
        let ship = self.identity.item;
        let installed = system.installed_squadron(ship).is_some_and(|(squadron, _, membership)|
            membership == self.control.membership && squadron.installation() == Some(self.installation)
                && squadron.identity().is_some_and(|identity| Arc::ptr_eq(&identity, &self.identity)));
        if system.id != self.identity.system || !system.ball_token_current(self.ball) || !installed
            || !system.owns_contact(ship, self.contact) { return None; }
        if !system.release_contact(ship, self.contact) { return None; }
        Some(ReleasedLandingContact { ball: self.ball, installation: self.installation,
            membership: self.control.membership, contact: self.contact })
    }
}

/// Claim an in-range squadron for its currently connected carrier pilot.
pub(crate) fn claim_landing(system: &mut System, owner: i64, parent: i64, fighter: i64) -> Option<LandingContact> {
    if owner <= 0 || parent <= 0 || fighter <= 0 || parent == fighter { return None; }
    let pilot = system.pilot_ball(owner)?;
    if pilot.id != parent || pilot.char_id != Some(owner) || pilot.owner_id != owner || pilot.mode == crate::space::MODE_WARP { return None; }
    if system.combat_phase(parent) != Some(CombatPhase::Live) { return None; }
    if !system.visible_to(owner, fighter) { return None; }
    let control = system.control_snapshot(fighter)?;
    if control.owner != owner || control.controller != Some(parent) || control.controller_owner != Some(owner)
        || system.controlled_craft.get(&fighter)?.contact_token().is_some() { return None; }
    let (squadron, _, membership) = system.installed_squadron(fighter)?;
    let installation = squadron.installation()?;
    let identity = squadron.identity()?;
    if membership != control.membership || squadron.live() == 0
        || system.combat_phase(fighter) != Some(CombatPhase::Live)
        || identity.item != fighter || identity.owner != owner || identity.system != system.id
        || identity.controller_ship != Some(parent) || identity.controller_character != Some(owner) {
        return None;
    }
    let carrier = system.sampled_ball(parent)?;
    let craft = system.sampled_ball(fighter)?;
    if craft.mode == crate::space::MODE_WARP || !carrier.pos.iter().chain(craft.pos.iter()).all(|v| v.is_finite())
        || !carrier.radius.is_finite() || !craft.radius.is_finite() || carrier.radius < 0.0 || craft.radius < 0.0 { return None; }
    let distance = crate::space::dist(carrier.pos, craft.pos) - f64::from(carrier.radius) - f64::from(craft.radius);
    if !distance.is_finite() || distance > FIGHTER_SCOOP_RANGE { return None; }
    let parent_fence = super::capture_parent(system, parent, fighter, owner)?;
    let ball = system.capture_ball(fighter)?;
    let contact = crate::space::targeting::next_generation();
    if !system.claim_contact(fighter, contact) { return None; }
    system.command(fighter, move |ball, stamp, actor| {
        let current = actor.controlled_craft.get(&fighter).and_then(|record| record.contact_token()) == Some(contact)
            && actor.installed_squadron(fighter).is_some_and(|(squadron, _, generation)| generation == membership && squadron.installation() == Some(installation));
        if !current { return Vec::new(); }
        ball.stop();
        vec![event(stamp, "Stop", vec![Value::Int(fighter)])]
    });
    Some(LandingContact { identity, contact, control, ball, installation, parent: parent_fence })
}

/// Where one recall registration started; the tick then drives the movement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecallStart { Landing, Warping, Approaching, Refused }

/// A fighter-local recall navigation intent. It is not control authority: each
/// tick revalidates the shared control and drops the intent when that ends.
#[derive(Clone)]
pub(crate) struct FighterRecall {
    pub(crate) owner: i64,
    pub(crate) parent: i64,
    pub(crate) tube: i64,
    pub(crate) membership: u64,
    pub(crate) installation: u64,
    pub(crate) identity: infinity_service::identity::Identity,
    warp_issued: bool,
    follow_issued: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum ManualMovement {
    Stop,
    Point([f64; 3]),
    Follow { target: i64, range: f32, orbit: bool },
}

impl System {
    /// Validate the entire command in one actor turn before queuing any action.
    pub(crate) fn move_fighters(&mut self, identity: infinity_service::identity::Identity, ids: Vec<i64>, movement: ManualMovement) -> bool {
        let Some(parent) = identity.ship_id else { return false };
        let owner = identity.char_id;
        if identity.system_id != Some(self.id) || identity.station_id.is_some()
            || !self.pilot_ball(owner).is_some_and(|ball| ball.id == parent && ball.mode != crate::space::MODE_WARP)
            || self.combat_phase(parent) != Some(CombatPhase::Live) { return false; }
        if let ManualMovement::Follow { target, .. } = movement {
            if !self.visible_to(owner, target) || self.ball(target).is_none() || ids.contains(&target) { return false; }
        }
        let mut admitted = Vec::with_capacity(ids.len());
        for id in ids {
            if admitted.iter().any(|(existing, _, _, _)| *existing == id) { continue; }
            let Some(control) = self.control_snapshot(id) else { return false };
            let Some((squadron, _, membership)) = self.installed_squadron(id) else { return false };
            let Some(installation) = squadron.installation() else { return false };
            if control.owner != owner || control.controller != Some(parent) || control.controller_owner != Some(owner)
                || control.membership != membership || self.combat_phase(id) != Some(CombatPhase::Live)
                || !self.visible_to(owner, id) || self.fighter_recall.contains_key(&id)
                || self.controlled_craft.get(&id).and_then(|record| record.contact_token()).is_some()
                || self.ball(id).is_none_or(|ball| ball.mode == crate::space::MODE_WARP) { return false; }
            admitted.push((id, membership, installation, control.control_epoch));
        }
        for (id, membership, installation, epoch) in admitted {
            if let Some(squadron) = self.actor_combat.get_mut(&id).and_then(|record| record.health.squadron_mut()) {
                for order in squadron.orders.iter_mut().flatten() { order.manual_navigation = true; }
            }
            self.command(id, move |ball, stamp, system| {
                let valid = ball.owner_id == owner && system.controlled_craft.get(&id).is_some_and(|control|
                    control.controller == Some(parent) && control.controller_owner == Some(owner) && control.control_epoch == epoch)
                    && system.installed_squadron(id).is_some_and(|(squadron, _, current)| current == membership && squadron.installation() == Some(installation))
                    && !system.fighter_recall.contains_key(&id)
                    && system.controlled_craft.get(&id).and_then(|record| record.contact_token()).is_none();
                if !valid { return Vec::new(); }
                let mut events = match movement {
                    ManualMovement::Stop => { ball.stop(); return vec![event(stamp, "Stop", vec![Value::Int(id)])]; }
                    ManualMovement::Point(point) => {
                        if !ball.goto_point(point) { return Vec::new(); }
                        vec![event(stamp, "GotoPoint", vec![Value::Int(id), Value::Float(point[0]), Value::Float(point[1]), Value::Float(point[2])])]
                    }
                    ManualMovement::Follow { target, range, orbit } => {
                        let Some(other) = system.ball(target) else { return Vec::new() };
                        if !(if orbit { ball.orbit(other, range) } else { ball.follow_ball(other, range) }) { return Vec::new(); }
                        vec![event(stamp, if orbit { "Orbit" } else { "FollowBall" }, vec![Value::Int(id), Value::Int(target), Value::Float(f64::from(range))])]
                    }
                };
                ball.set_speed_fraction(1.0);
                events.push(event(stamp, "SetSpeedFraction", vec![Value::Int(id), Value::Float(1.0)]));
                events
            });
        }
        true
    }
}

impl System {
    /// Register one recall navigation intent from an authenticated caller.
    pub(crate) fn start_recall(&mut self, identity: &infinity_service::identity::Identity, parent: i64, fighter: i64, tube: i64) -> RecallStart {
        let owner = identity.char_id;
        if owner <= 0 || parent <= 0 || fighter <= 0 || parent == fighter { return RecallStart::Refused; }
        let Some(pilot) = self.pilot_ball(owner) else { return RecallStart::Refused };
        if pilot.id != parent || pilot.char_id != Some(owner) || pilot.owner_id != owner || pilot.mode == crate::space::MODE_WARP { return RecallStart::Refused; }
        if self.combat_phase(parent) != Some(CombatPhase::Live) || !self.visible_to(owner, fighter) { return RecallStart::Refused; }
        let Some(control) = self.control_snapshot(fighter) else { return RecallStart::Refused };
        let Some((squadron, _, membership)) = self.installed_squadron(fighter) else { return RecallStart::Refused };
        let Some(installation) = squadron.installation() else { return RecallStart::Refused };
        let Some(craft) = squadron.identity() else { return RecallStart::Refused };
        if control.owner != owner || control.controller != Some(parent) || control.controller_owner != Some(owner)
            || membership != control.membership || self.combat_phase(fighter) != Some(CombatPhase::Live)
            || craft.item != fighter || craft.owner != owner || craft.system != self.id
            || craft.controller_ship != Some(parent) || craft.controller_character != Some(owner)
            || self.controlled_craft.get(&fighter).and_then(|record| record.contact_token()).is_some() {
            return RecallStart::Refused;
        }
        let Some(carrier) = self.sampled_ball(parent) else { return RecallStart::Refused };
        let Some(ball) = self.sampled_ball(fighter) else { return RecallStart::Refused };
        if ball.mode == crate::space::MODE_WARP || !carrier.pos.iter().chain(ball.pos.iter()).all(|value| value.is_finite()) { return RecallStart::Refused; }
        let distance = crate::space::dist(carrier.pos, ball.pos) - f64::from(carrier.radius) - f64::from(ball.radius);
        if !distance.is_finite() { return RecallStart::Refused; }
        self.stop_fighter_abilities(fighter);
        self.fighter_recall.insert(fighter, FighterRecall {
            owner, parent, tube, membership, installation, identity: *identity, warp_issued: false, follow_issued: false,
        });
        if distance <= FIGHTER_SCOOP_RANGE { RecallStart::Landing }
        else if distance > FIGHTER_MIN_WARP_DISTANCE { RecallStart::Warping }
        else { RecallStart::Approaching }
    }

    fn recall_intent_current(&self, fighter: i64, intent: &FighterRecall) -> bool {
        let Some(control) = self.control_snapshot(fighter) else { return false };
        if control.owner != intent.owner || control.controller != Some(intent.parent) || control.controller_owner != Some(intent.owner) { return false; }
        let Some((squadron, _, membership)) = self.installed_squadron(fighter) else { return false };
        membership == intent.membership && squadron.installation() == Some(intent.installation)
            && squadron.identity().is_some_and(|identity| identity.item == fighter && identity.system == self.id
                && identity.controller_ship == Some(intent.parent) && identity.controller_character == Some(intent.owner))
    }

    /// Drive every retained recall intent on the existing tick. It revalidates
    /// shared control, follows the moving carrier, requests one legal shared
    /// warp when far, and hands physical contact to the real Landing. No SQL,
    /// fit reload or new timer runs here.
    pub(in crate::space) fn think_fighter_recall(&mut self) {
        if self.fighter_recall.is_empty() { return; }
        let mut ids = std::mem::take(&mut self.fighter_recall_ids);
        ids.extend(self.fighter_recall.keys().copied());
        for &fighter in &ids {
            let Some(intent) = self.fighter_recall.get(&fighter).cloned() else { continue };
            if !self.recall_intent_current(fighter, &intent) { self.fighter_recall.remove(&fighter); continue; }
            let Some(carrier) = self.sampled_ball(intent.parent) else { self.fighter_recall.remove(&fighter); continue };
            let Some(ball) = self.sampled_ball(fighter) else { self.fighter_recall.remove(&fighter); continue };
            let distance = crate::space::dist(carrier.pos, ball.pos) - f64::from(carrier.radius) - f64::from(ball.radius);
            if !distance.is_finite() { self.fighter_recall.remove(&fighter); continue; }
            if ball.mode == crate::space::MODE_WARP {
                if let Some(intent) = self.fighter_recall.get_mut(&fighter) { intent.warp_issued = false; intent.follow_issued = false; }
                continue;
            }
            if distance <= FIGHTER_SCOOP_RANGE {
                let Some(world) = self.world.upgrade() else { self.fighter_recall.remove(&fighter); continue; };
                match crate::services::fighters::reserve_landing(&intent.identity, &world, fighter, intent.tube) {
                    Ok(reservation) => {
                        self.fighter_recall.remove(&fighter);
                        self.defer(async move { reservation.wait().await; });
                    }
                    Err(_) => {}
                }
                continue;
            }
            if distance > FIGHTER_MIN_WARP_DISTANCE && !intent.warp_issued {
                let operands = self.with_combat_fit(fighter, |fit, key, _| {
                    let factor = crate::services::ship::fitted_warp_factor(fit, key).ok()?;
                    Some((factor, fit.dogma.value(key, infinity_core::consts::dogma::ATTR_WARP_SCRAMBLE_STATUS) > 0.0))
                }).flatten();
                let revision = self.projection_revision(fighter);
                let destination = crate::space::system::warp::WarpDestination::Ordinary {
                    point: carrier.pos, object_radius: Some(f64::from(carrier.radius)), min_range: 0.0,
                };
                let queued = match operands {
                    Some((factor, scrambled)) => matches!(
                        crate::services::ship::commit_warp(self, fighter, revision, scrambled, factor, destination, None).admission,
                        crate::services::ship::WarpCommit::Queued),
                    None => false,
                };
                if queued {
                    if let Some(intent) = self.fighter_recall.get_mut(&fighter) { intent.warp_issued = true; intent.follow_issued = false; }
                    continue;
                }
                // Warp refused (bubble/scram/mode): fall through to sublight follow.
            }
            if distance > FIGHTER_MIN_WARP_DISTANCE && intent.warp_issued { continue; }
            if intent.follow_issued { continue; }
            let range = f64::from(carrier.radius) + f64::from(ball.radius);
            let parent = intent.parent;
            self.command(fighter, move |ball, stamp, system| {
                if system.fighter_recall.get(&fighter).is_none() { return Vec::new(); }
                let Some(target) = system.ball(parent) else { return Vec::new(); };
                if !ball.follow_ball(target, range as f32) { return Vec::new(); }
                ball.set_speed_fraction(1.0);
                vec![event(stamp, "FollowBall", vec![Value::Int(fighter), Value::Int(parent), Value::Float(range)]),
                    event(stamp, "SetSpeedFraction", vec![Value::Int(fighter), Value::Float(1.0)])]
            });
            if let Some(intent) = self.fighter_recall.get_mut(&fighter) { intent.follow_issued = true; }
        }
        ids.clear();
        self.fighter_recall_ids = ids;
    }
}
