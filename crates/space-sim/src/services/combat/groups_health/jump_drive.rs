//! All-or-nothing direct-jump capacitor debit on the canonical capacitor map.
//! The source transition freezes the hull while its travel transaction runs.
//! Rollback recharges the unpaid level from its original anchor, rather than
//! injecting the nominal payment after recharging the lower paid level.
use super::*;

pub(crate) struct Payment {
    before: f64,
    capacity: f64,
    tau: f64,
    at: i64,
}

pub(crate) fn debit(s: &mut crate::space::System, ship: i64, generation: u64, token: u64,
    capacity: f64, tau: f64, amount: f64) -> Option<Payment> {
    if s.combat_membership_generation(ship) != Some(generation)
        || s.combat_phase(ship) != Some(crate::space::combat::CombatPhase::Transition { token })
        || !amount.is_finite() || amount <= 0.0 { return None; }
    let at = filetime_now();
    let result = mutate(&mut state().capacitor, ship, capacity, tau, at, Operation::RefuseDrain(amount));
    if result.amount != amount { return None; }
    if let Some(pilot) = s.ball(ship).and_then(|ball| ball.char_id) {
        let change = attribute_change(pilot, Value::Int(ship), ATTR_CHARGE, Value::Float(result.after), Value::Float(result.before));
        s.notify_pilot(pilot, "OnModuleAttributeChanges", vec![Value::list([change])]);
    }
    Some(Payment { before: result.before, capacity, tau, at })
}

impl Payment {
    pub(crate) fn rollback(self, s: &mut crate::space::System, ship: i64, generation: u64, token: u64) {
        if s.combat_membership_generation(ship) != Some(generation)
            || s.combat_phase(ship) != Some(crate::space::combat::CombatPhase::Transition { token }) { return; }
        let now = filetime_now();
        let level = recharge(self.before, self.capacity, self.tau,
            (now - self.at).max(0) as f64 / FILETIME_SECOND as f64);
        let old = state().capacitor.insert(ship, (level, now)).map_or(level, |(level, _)| level);
        if let Some(pilot) = s.ball(ship).and_then(|ball| ball.char_id) {
            let change = attribute_change(pilot, Value::Int(ship), ATTR_CHARGE, Value::Float(level), Value::Float(old));
            s.notify_pilot(pilot, "OnModuleAttributeChanges", vec![Value::list([change])]);
        }
    }
}
