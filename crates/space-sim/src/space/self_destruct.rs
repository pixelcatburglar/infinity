//! Transient, actor-owned ship and capsule self-destruct countdowns.
//! `menuFunctions.py` supplies the current hull ID; celestialCheckers reads
//! slim.selfDestructTime and gameui.OnRemoteMessage consumes catalogue keys.
//! Reuses the safe-logoff binding/session lease and actor membership generation.
//! Restart discards countdowns. Expiry enters the existing combat/loss authority,
//! including insurance, drops, capsule replacement and medical body loss; no
//! countdown path queries or writes the database or takes the economy lock.
//! Owner initiation carries the SDE type name and seconds; destruction carries
//! the type ID, and abort carries a remaining FILETIME interval. The client
//! localization templates' Other variants add the pilot identity and go only
//! to informed observers that can currently see the original hull.

use std::sync::{Arc, Weak};
use infinity_core::{messages::self_destruct as labels, session::OnlineSession, time};
use infinity_service::call::{CallError, notify_error};
use marshal::Value;
use super::{System, World, containment::PilotBinding, safe_logoff::{Reason, Ticket}};
use super::system::observers::DestinyAudience;

/// Client-standard self-destruct duration, in seconds (menuFunctions.SelfDestruct).
const COUNTDOWN_SECONDS: i64 = 120;

#[derive(Clone)]
pub(super) struct Countdown {
    lease: Ticket,
    binding: Weak<PilotBinding>,
    membership: u64,
    serial: u64,
    type_id: i32,
}

enum Notice { Started(Value), Aborted, Immediate }

impl System {
    /// Owner messages bypass the optional observer notification preference.
    /// Other templates go only to the hull's currently visible scene audience.
    fn notify_self_destruct(&mut self, countdown: &Countdown, notice: Notice) {
        use infinity_core::messages as messages;
        let character = countdown.lease.character;
        let type_id = i64::from(countdown.type_id);
        let remaining = (countdown.lease.deadline - self.safe_logoff_sim_time()).max(0);
        let (owner, owner_fields, other, other_fields) = match notice {
            Notice::Started(name) => (
                messages::MSG_SELF_DESTRUCT_INITIATED,
                Value::dict([("what", name), ("when", Value::Int(COUNTDOWN_SECONDS))]),
                messages::MSG_SELF_DESTRUCT_INITIATED_OTHER,
                Value::dict([("charID", Value::Int(character)), ("shipTypeID", Value::Int(type_id)),
                    ("timeRemaining", Value::Int(remaining))]),
            ),
            Notice::Aborted => (
                messages::MSG_SELF_DESTRUCT_ABORTED,
                Value::dict([("timeLeft", Value::Int(remaining))]),
                messages::MSG_SELF_DESTRUCT_ABORTED_OTHER,
                Value::dict([("charID", Value::Int(character)), ("timeLeft", Value::Int(remaining))]),
            ),
            Notice::Immediate => (
                messages::MSG_SELF_DESTRUCT_IMMEDIATE,
                Value::dict([("shipTypeID", Value::Int(type_id))]),
                messages::MSG_SELF_DESTRUCT_IMMEDIATE_OTHER,
                Value::dict([("charID", Value::Int(character)), ("shipTypeID", Value::Int(type_id))]),
            ),
        };
        if let Some(binding) = countdown.binding.upgrade() {
            let _ = binding.sender().send(("OnRemoteMessage".into(), vec![Value::str(owner), owner_fields]));
        }
        let Some(ball) = self.ball(countdown.lease.ship) else { return };
        let audience = DestinyAudience::Visible { id: ball.id, cloak: ball.cloak };
        for (observer, ego) in self.scene_observers(&audience) {
            if ego != countdown.lease.ship {
                self.emit_scene_notify(observer, "OnRemoteMessage", vec![Value::str(other), other_fields.clone()]);
            }
        }
    }

    pub(super) fn cancel_pilot_self_destruct(&mut self, character: i64) {
        if let Some(ship) = self.pilot_ball(character).map(|ball| ball.id) {
            self.cancel_self_destruct(ship);
        }
    }

    pub(super) fn cancel_self_destruct(&mut self, ship: i64) -> bool {
        let Some(countdown) = self.self_destructs.remove(&ship) else { return false };
        self.publish_slim_field(ship, "selfDestructTime", None);
        self.notify_self_destruct(&countdown, Notice::Aborted);
        true
    }

    fn self_destruct_identity(&self, countdown: &Countdown, binding: &Arc<PilotBinding>) -> bool {
        self.safe_logoff_identity(binding, &countdown.lease)
            && self.pilot_ball(countdown.lease.character).is_some_and(|ball|
                ball.owner_id == countdown.lease.character)
            && self.persistent_generation(countdown.lease.ship) == Some(countdown.membership)
            && self.combat_membership_generation(countdown.lease.ship) == Some(countdown.membership)
            && self.combat_phase(countdown.lease.ship) == Some(super::combat::CombatPhase::Live)
    }
}

fn deadline(actor: &mut System, countdown: Countdown, db: crate::db::Db) {
    let ship = countdown.lease.ship;
    if !actor.self_destructs.get(&ship).is_some_and(|live| live.serial == countdown.serial) { return; }
    let Some(binding) = countdown.binding.upgrade() else {
        actor.cancel_self_destruct(ship);
        return;
    };
    if !actor.self_destruct_identity(&countdown, &binding) {
        actor.cancel_self_destruct(ship);
        return;
    }
    let remaining = countdown.lease.deadline - actor.safe_logoff_sim_time();
    if remaining > 0 {
        actor.schedule(time::ms_from_filetime_ticks(remaining) as u64,
            move |actor| deadline(actor, countdown, db));
        return;
    }
    // Consume before admitting lethal damage: external death and this timer
    // compete for the combat authority's single first-lethal token.
    actor.self_destructs.remove(&ship);
    actor.publish_slim_field(ship, "selfDestructTime", None);
    let source = crate::services::combat::damage::DamageSource {
        force_origin: Some(infinity_service::facts::FactOrigin::Natural),
        ..Default::default()
    };
    match crate::services::combat::damage::apply_damage_in_actor(
        actor, &db, countdown.lease.system, ship, [0.0; 4], source, true,
    ) {
        Ok(Some((outcome, receipt))) if outcome.lethal => {
            actor.notify_self_destruct(&countdown, Notice::Immediate);
            if let Some(receipt) = receipt {
                actor.defer(async move {
                    match receipt.await {
                        Ok(Ok(())) => {}
                        result => tracing::warn!(ship, ?result, "self-destruct loss settlement failed"),
                    }
                });
            }
        }
        result => tracing::warn!(ship, ?result, "self-destruct damage admission failed"),
    }
}

impl World {
    pub(crate) async fn self_destruct(&self, binding: Arc<PilotBinding>, expected: OnlineSession,
        abort: bool) -> Result<(), CallError> {
        let (Some(system), Some(ship)) = (expected.system_id, expected.ship_id) else {
            return Err(notify_error(labels::NOT_CURRENT_SHIP));
        };
        let db = self.db().clone();
        self.with(system, move |actor| {
            let membership = actor.persistent_generation(ship)
                .ok_or_else(|| notify_error(labels::NOT_CURRENT_SHIP))?;
            let countdown = Countdown {
                lease: Ticket { generation: 0, character: expected.character_id, ship, system,
                    session: expected.session_id,
                    deadline: actor.safe_logoff_sim_time() + time::filetime_ticks_from_seconds(COUNTDOWN_SECONDS) },
                binding: Arc::downgrade(&binding), membership,
                serial: super::targeting::next_generation(),
                type_id: actor.pilot_ball(expected.character_id).map(|ball| ball.type_id)
                    .ok_or_else(|| notify_error(labels::NOT_CURRENT_SHIP))?,
            };
            if !actor.self_destruct_identity(&countdown, &binding) {
                return Err(notify_error(labels::NOT_CURRENT_SHIP));
            }
            if abort {
                return if actor.cancel_self_destruct(ship) { Ok(()) }
                    else { Err(notify_error(labels::NOT_COUNTING)) };
            }
            if actor.self_destructs.contains_key(&ship) { return Err(notify_error(labels::ALREADY_COUNTING)); }
            if actor.is_damage_immune(ship) { return Err(notify_error(labels::UNAVAILABLE)); }
            let type_name = actor.sde().and_then(|sde| sde.types.get(countdown.type_id))
                .and_then(|kind| kind.name.as_deref())
                .ok_or_else(|| CallError::Internal(anyhow::anyhow!("self-destruct hull type name unavailable")))?;
            let type_name = Value::unicode(type_name);
            binding.abort_safe_logoff(Reason::Session);
            actor.uncloak(ship);
            actor.self_destructs.insert(ship, countdown.clone());
            actor.publish_slim_field(ship, "selfDestructTime", Some(Value::Int(countdown.lease.deadline)));
            actor.notify_self_destruct(&countdown, Notice::Started(type_name));
            actor.schedule(time::seconds_to_ms(COUNTDOWN_SECONDS as f64),
                move |actor| deadline(actor, countdown, db));
            Ok(())
        }).await.ok_or_else(|| notify_error(labels::NOT_CURRENT_SHIP))?
    }
}
