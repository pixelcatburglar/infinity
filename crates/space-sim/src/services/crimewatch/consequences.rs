//! One accepted action's inherited Crimewatch deadlines.
//! The plan freezes, under one state lock, only the recipient slots that
//! would actually extend the helper, and the actor applies them after the
//! source commit. It is not an ownership permission or an idempotency key.
//! A theft plan freezes the suspect deadline one committed unauthorized
//! loot take owes; the actor applies it after the source commit.

use super::{control::TimerKind, state, timers, PendingConcord};
use infinity_core::time::filetime_now;
use crate::space::System;

const SLOTS: usize = 5;
const KINDS: [TimerKind; SLOTS] = [TimerKind::Weapons, TimerKind::Pvp, TimerKind::Npc, TimerKind::Criminal, TimerKind::Suspect];

/// One accepted action's changed helper slots.
#[derive(Clone)]
pub(crate) struct ConsequencePlan {
    helper: i64,
    slots: [Option<(TimerKind, i64)>; SLOTS],
}

impl ConsequencePlan {
    /// Compare the recipient's live deadlines with the helper's current ones
    /// under one existing state lock. Only slots that are actually later are
    /// frozen; expired and unchanged slots are absent and cost nothing.
    pub(crate) fn inherit(helper: i64, recipient: i64, at: i64) -> Self {
        let st = state();
        let recipient_pilot = st.pilots.get(&recipient);
        let helper_pilot = st.pilots.get(&helper);
        let mut slots = [None; SLOTS];
        for (index, kind) in KINDS.into_iter().enumerate() {
            let deadline = recipient_pilot.map(|pilot| pilot.until(kind)).unwrap_or(0);
            if deadline <= at { continue; }
            let current = helper_pilot.map(|pilot| pilot.until(kind)).unwrap_or(0);
            if deadline <= current { continue; }
            slots[index] = Some((kind, deadline));
        }
        Self { helper, slots }
    }

    /// Freeze the suspect deadline one committed unauthorized loot take owes
    /// its taker. The deadline is absolute: a late proof publishes only the
    /// remaining original time, never a fresh duration.
    pub(crate) fn theft(character: i64, deadline: i64) -> Self {
        let mut slots = [None; SLOTS];
        slots[KINDS.iter().position(|kind| *kind == TimerKind::Suspect).expect("suspect slot")] = Some((TimerKind::Suspect, deadline));
        Self { helper: character, slots }
    }

    pub(crate) fn helper(&self) -> i64 { self.helper }

    /// Extend the prepared slots and publish their notices/roster inside the
    /// actor turn. No database, no `World` call, and no fresh duration.
    pub(crate) fn apply_in_actor(&self, system: &System) -> Applied {
        let now = filetime_now();
        let policy = &infinity_config::game().crimewatch;
        let security = system.sde().and_then(|sde| sde.map.system(system.system_id())).and_then(|row| row.security).unwrap_or(0.0);
        let mut started = [None; SLOTS];
        let mut count = 0usize;
        let mut concord = None;
        let mut flag_notified = false;
        {
            let mut st = state();
            for entry in self.slots.iter().flatten() {
                let (kind, deadline) = *entry;
                if deadline <= now { continue; }
                let current = st.pilots.get(&self.helper).map(|pilot| pilot.until(kind)).unwrap_or(0);
                if deadline <= current { continue; }
                if let Some(generation) = timers::write_deadline(&mut st, self.helper, kind, deadline, true, now) {
                    started[count] = Some((kind, generation));
                    count += 1;
                }
                let flag_slot = matches!(kind, TimerKind::Criminal | TimerKind::Suspect);
                if flag_slot && flag_notified { continue; }
                let (event, code, until) = timers::notice(&st, self.helper, kind, now);
                system.notify_pilot(self.helper, event, vec![marshal::Value::Int(code), until.map(marshal::Value::Int).unwrap_or(marshal::Value::None)]);
                if flag_slot {
                    flag_notified = true;
                    let (slot_index, ..) = st.pilots.get(&self.helper)
                        .map(|pilot| super::effective_flag(pilot, now)).unwrap_or((0, super::CRIMINAL_IDLE, None));
                    let flags = timers::criminal_flag_roster(self.helper, slot_index);
                    for pilot in system.pilots().filter_map(|ball| ball.char_id) {
                        system.notify_pilot(pilot, "OnSystemCriminalFlagUpdates", flags.clone());
                    }
                }
                if kind == TimerKind::Criminal {
                    concord = super::reserve_concord(&mut st, policy.concord_enabled, security, policy.highsec_threshold, self.helper).map(PendingConcord);
                }
            }
        }
        Applied { started, concord, security }
    }
}

/// Actor-side effects that need the outer owner: expiry workers and the
/// reserved CONCORD response, which the established defer owner dispatches
/// outside the actor (never `World` from inside it).
pub(crate) struct Applied {
    started: [Option<(TimerKind, u64)>; SLOTS],
    concord: Option<PendingConcord>,
    security: f64,
}

/// Hand the accepted plan's outer work to the system's defer owner.
pub(crate) fn finish(system: &System, plan: &ConsequencePlan, applied: Applied) {
    let helper = plan.helper();
    let Applied { started, concord, security } = applied;
    let Some(world) = system.combat_world() else { return };
    for (kind, generation) in started.into_iter().flatten() {
        timers::spawn_expiry(&world, helper, kind, generation);
    }
    if let Some(ticket) = concord {
        let system_id = system.system_id();
        system.defer(async move { super::dispatch_concord(world, system_id, ticket, security); });
    }
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
