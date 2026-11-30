//! Client-facing fighter snapshot values. Row and ability-state shapes follow
//! the current client `shipFighterState.py` contract; slot keys are integers.

use marshal::Value;

use crate::lua::content::fighters::FighterType;
use crate::space::fighters::resources::{MemberSlot, MemberSlots, project_slot};

/// `(tubeFlagID, fighterItemID, fighterTypeID, squadronSize)`.
pub(crate) fn row(tube: i64, item: i64, type_id: i32, size: i64) -> Value {
    Value::Tuple(vec![Value::Int(tube), Value::Int(item), Value::Int(i64::from(type_id)), Value::Int(size)])
}

/// One fighter's `(chargeStates, cooldownStates)`. Both dictionaries are keyed
/// by the integer slot id; the projection is the existing shared one.
pub(crate) fn ability_state(fighter: i64, spec: &FighterType, members: &[MemberSlots], now: i64) -> Result<(Value, Value), &'static str> {
    let mut charges = Vec::new();
    let mut cooldowns = Vec::new();
    for slot in &spec.slots {
        let index = usize::try_from(slot.slot).map_err(|_| "invalid fighter slot")?;
        let mut column: Vec<&MemberSlot> = Vec::with_capacity(members.len());
        for slots in members {
            column.push(slots.get(index).and_then(|slot| slot.as_ref()).ok_or("missing fighter slot")?);
        }
        let projection = project_slot(slot, column.into_iter(), now)?;
        let key = Value::Int(i64::from(slot.slot));
        if let Some(remaining) = projection.remaining { charges.push((key.clone(), Value::Int(remaining))); }
        if let Some(cooldown) = projection.cooldown {
            cooldowns.push((key, Value::Tuple(vec![Value::Int(cooldown.started_at), Value::Int(cooldown.ends_at)])));
        }
    }
    Ok((Value::Int(fighter), Value::Tuple(vec![Value::Dict(charges), Value::Dict(cooldowns)])))
}
