//! Warfare-buff pulse effects: command-burst source spheres and recipient
//! links from `dbuff/common/baseBurstEffect.py`, plus the Phenomena
//! `effects.TitanEffectGenerator` GUID. The SDE rows carry empty GUIDs;
//! encoding uses the shared fourteen-argument `special_fx` constructor.
//! No sustained/replayed FX is owned here. TitanEffectGenerator's native
//! resolution and visibility have not been verified; no substitute is emitted.

use super::command_burst::CommandBurstFamily;
use crate::space::{special_fx, FxModule, System};
use marshal::Value;

/// `(sourceVFXEffect, targetVFXEffect)` client effect names of one family.
pub(crate) fn command_burst_guids(family: CommandBurstFamily) -> (&'static str, &'static str) {
    match family {
        CommandBurstFamily::Armor => ("effects.WarfareLinkSphereArmor", "effects.WarfareLinkArmor"),
        CommandBurstFamily::Information => ("effects.WarfareLinkSphereInformation", "effects.WarfareLinkInformation"),
        CommandBurstFamily::Mining => ("effects.WarfareLinkSphereMining", "effects.WarfareLinkMining"),
        CommandBurstFamily::Shield => ("effects.WarfareLinkSphereShield", "effects.WarfareLinkShield"),
        CommandBurstFamily::Skirmish => ("effects.WarfareLinkSphereSkirmish", "effects.WarfareLinkSkirmish"),
        CommandBurstFamily::Phenomena => ("effects.TitanEffectGenerator", "effects.TitanEffectGenerator"),
    }
}

/// Publish one transient burst effect about `ship`: the sphere when `target`
/// is None (the source), the link when `target` names the source ship (a
/// recipient). Fourteen OnSpecialFX arguments, start=1, active=0.
pub(crate) fn emit_command_burst_fx(system: &mut System, ship: i64, module: Option<FxModule>, target: Option<i64>, family: CommandBurstFamily, duration: Value) {
    let (sphere, link) = command_burst_guids(family);
    let guid = if target.is_some() { link } else { sphere };
    system.publish_destiny(ship, move |stamp| vec![special_fx(stamp, ship, module, target, None, guid, false, 1, 0, duration, 0, None, 0, Value::None)]);
}
