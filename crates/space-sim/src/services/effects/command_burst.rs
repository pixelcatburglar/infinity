//! Timed warfare-buff pulses: charged fleet command bursts and the uncharged
//! Titan Phenomena Generator (SDE effect 6753). Mirrors
//! `dbuff/common/baseBurstEffect.py`, `dbuff/client/incomingDbuffTracker.py`
//! and `eve/client/script/parklife/dbuffClient.py`. Effective pulse inputs
//! come from the resident fit; fleet membership is read only for charged
//! bursts. Phenomena select all in-range ships in one actor turn and use the
//! shared cycle capacitor/fuel owners, never ammunition. Landed inputs use
//! the shared timed dbuff source and expiry owners: range changes and source
//! departure do not revoke them. Successful Phenomena pulses refresh the
//! existing weapons timer. POS force-field and tether eligibility remain
//! unsupported; the TitanEffectGenerator GUID is not native-visibility verified.

use infinity_core::consts::dogma::{ATTR_BUFF_DURATION, ATTR_WARFARE_BUFF_IDS, ATTR_WARFARE_BUFF_VALUES};
use super::{lifecycle::{Cycle, CycleOutcome}, parameters::{MasterPacket, MemberInputs}, registry::EffectAttribute, weapons::consume_charge, command_burst_fx::emit_command_burst_fx, notify};
use crate::services::{combat::Ctx}; use infinity_service::call::CallError;
use infinity_dogma::{Key, runtime::COMMAND_BURST_NAMESPACE, runtime::RuntimeReceiverKey, runtime::RuntimeSourceKey};
use crate::space::{dbuff::TimedRuntimeInput, dist, FxModule, System};
use marshal::Value;
/// `environment/spaceObject/repository.py` non-ship group overrides whose
/// current SDE category is Entity; IDs are `inventorycommon/const.py` groups.
/// Entity's default EntityShip and its Drone/EntitySleeper subclasses are
/// ships, but a brain alone does not turn a sentry or structure into one.
const NON_SHIP_ENTITY_GROUPS: [i32; 21] = [
    323, // groupBillboard
    319, // groupLargeCollidableStructure
    494, // groupDeadspaceOverseersStructure
    496, // groupDeadspaceOverseersBelongings
    335, // groupTemporaryCloud
    383, // groupDestructibleSentryGun
    495, // groupDeadspaceOverseersSentry
    180, // groupProtectiveSentryGun
    99, // groupSentryGun
    infinity_core::consts::GROUP_SPEW_CONTAINER,
    306, // groupSpawnContainer
    925, // groupControlBunker
    952, // groupMissionContainer
    922, // groupCapturePointTower
    4073, // groupTemporaryCollidableStructure
    2009, // groupPrecursorCache
    1929, // groupIrregularUnidentified
    4500, // groupBrawlCloud
    4504, // groupBrawlCollectibleCloud
    4163, // groupBrawlEntropyModule
    4536, // groupBrawlDungeonGuard
];

fn phenomena_ship(s: &System, id: i64, type_id: i32) -> bool {
    use infinity_core::consts::{CATEGORY_ENTITY, CATEGORY_SHIP};
    s.sde().and_then(|sde| sde.types.get(type_id)).is_some_and(|ty|
        ty.category_id == Some(CATEGORY_SHIP)
            || ty.category_id == Some(CATEGORY_ENTITY) && s.is_npc(id)
                && ty.group_id.is_some_and(|group| !NON_SHIP_ENTITY_GROUPS.contains(&group)))
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CommandBurstFamily { Armor, Shield, Skirmish, Information, Mining, Phenomena }

impl CommandBurstFamily {
    /// Phenomena carry their own warfare buffs and burn fuel, not charges.
    pub(crate) fn requires_charge(self) -> bool { self != Self::Phenomena }
}

/// One collection slot of the module's effective buff set (id 0 = unused).
#[derive(Clone, Copy, Debug)]
pub(crate) struct WarfareBuff { pub(crate) id: i32, pub(crate) value: f64 }

/// One pulse's frozen inputs captured from the resident fit.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CommandBurstInputs {
    pub(crate) family: CommandBurstFamily,
    pub(crate) module_item: i64,
    pub(crate) module_type: i32,
    pub(crate) module_incarnation: u64,
    pub(crate) duration_ms: i64,
    pub(crate) range_m: f64,
    pub(crate) buffs: [WarfareBuff; 4],
}

/// Source identity of one module incarnation (typed namespace, never a plain
/// u16). `source_ship` is not part of the identity: fitted module items are
/// unique server-wide, so a refit of the same module on the same ship keeps
/// the key.
pub(crate) fn command_burst_source_key(_source_ship: i64, source_module: i64, module_incarnation: u64) -> RuntimeSourceKey {
    RuntimeSourceKey { producer: COMMAND_BURST_NAMESPACE, source_id: source_module, incarnation: module_incarnation }
}

/// Read the module's effective warfare-buff set and pulse shape from the
/// resident fit; the loaded charge's own warfare-charge multipliers already
/// contribute through the fit's `Key::Charge` node and are never reapplied
/// here. An invalid SDE or charge row is an internal fault, not a refusal.
pub(super) fn capture(fit: &infinity_dogma::Evaluator, cycle: &Cycle, family: CommandBurstFamily) -> Result<CommandBurstInputs, CallError> {
    let module = &cycle.modules[0];
    let key = Key::Module(module.id);
    let module_incarnation = cycle.source_membership
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("command burst captured before membership binding")))?;
    let duration_ms = fit.value(key, ATTR_BUFF_DURATION);
    if !duration_ms.is_finite() || duration_ms <= 0.0 {
        return Err(CallError::Internal(anyhow::anyhow!("command burst buff duration invalid")));
    }
    let range_m = cycle.effect.attribute(EffectAttribute::Range).map_or(0.0, |attr| fit.value(key, attr));
    if !range_m.is_finite() {
        return Err(CallError::Internal(anyhow::anyhow!("command burst range invalid")));
    }
    let mut buffs = [WarfareBuff { id: 0, value: 0.0 }; 4];
    for (index, slot) in buffs.iter_mut().enumerate() {
        let id = fit.value(key, ATTR_WARFARE_BUFF_IDS[index]) as i32;
        let value = fit.value(key, ATTR_WARFARE_BUFF_VALUES[index]);
        if id <= 0 { continue; }
        if fit.sde().dbuffs.get(id).is_none() || !value.is_finite() {
            return Err(CallError::Internal(anyhow::anyhow!("command burst warfare buff invalid")));
        }
        *slot = WarfareBuff { id, value };
    }
    Ok(CommandBurstInputs {
        family, module_item: module.id, module_type: module.type_id, module_incarnation,
        duration_ms: duration_ms as i64, range_m, buffs,
    })
}

/// Pay ammunition only for charged bursts, then select and land recipients.
/// Capacitor and isotope fuel have already been paid by the shared begin owner.
pub(super) async fn start(cx: &Ctx, cycle: &mut Cycle) -> Result<CycleOutcome, CallError> {
    let Some(MasterPacket::CommandBurst(inputs)) = cycle.inputs.frame.as_ref().map(|frame| &frame.packet) else {
        return Err(CallError::Internal(anyhow::anyhow!("command burst cycle captured without burst inputs")));
    };
    let inputs = *inputs;
    if inputs.family.requires_charge() {
        let (permit, token) = cycle.inputs.members.first_mut().map_or((None, None), MemberInputs::take_charge);
        if consume_charge(cx, permit, token).await.is_none() {
            return Ok(CycleOutcome::Stop("out of charges"));
        }
    }
    let members = if inputs.family.requires_charge() {
        crate::services::fleets::command_burst_members(cx.char_id)
    } else { Vec::new() };
    let (source_ship, source_char, cycle_duration) = (cx.ship_id, cx.char_id, cycle.duration_ms);
    let (membership, module, effect, generation) =
        (cycle.source_membership, cycle.modules[0].clone(), cycle.presented_effect, cycle.stop.clone());
    let boosted = cx.world.with(cx.system_id, move |s| {
        if inputs.family == CommandBurstFamily::Phenomena && !membership.is_some_and(|membership|
            super::lifecycle::source_subject_current(s, source_ship, source_char, membership, &module, effect, &generation)) {
            return None;
        }
        pulse(s, source_ship, source_char, inputs, &members, cycle_duration)
    }).await.flatten();
    match boosted {
        None => Ok(CycleOutcome::Stop("source lost or in warp")),
        Some(count) => {
            if inputs.family == CommandBurstFamily::Phenomena {
                crate::services::crimewatch::weapons_activate(&cx.world, cx.char_id);
            }
            cx.notify("OnFleetBoosted", notify::command_burst_fleet_boosted(inputs.module_type, count));
            Ok(CycleOutcome::Continue)
        }
    }
}

/// Select actual ships at the pulse's sampled positions, not a persistent aura.
/// Fleet bursts keep their fleet-only selection; Phenomena ignore pilot/fleet.
fn pulse(s: &mut System, source_ship: i64, source_char: i64, inputs: CommandBurstInputs, members: &[i64], cycle_duration: f64) -> Option<i64> {
    let source = s.sampled_ball(source_ship)?;
    let expires_at_ms = s.now_ms().saturating_add(inputs.duration_ms);
    let key = command_burst_source_key(source_ship, inputs.module_item, inputs.module_incarnation);
    let module = Some(FxModule::Item { item: Some(inputs.module_item), type_id: inputs.module_type });
    let in_range = |id: &i64| s.sampled_ball(*id).is_some_and(|ball| ball.cloak == 0
        && (*id == source_ship
            || dist(source.pos, ball.pos) - f64::from(source.radius) - f64::from(ball.radius) <= inputs.range_m));
    let recipients: Vec<i64> = if inputs.family == CommandBurstFamily::Phenomena {
        s.balls().filter(|ball| phenomena_ship(s, ball.id, ball.type_id))
            .map(|ball| ball.id).filter(in_range).collect()
    } else {
        std::iter::once(source_ship).chain(members.iter().copied()
            .filter(|member| *member != source_char)
            .filter_map(|member| s.pilot_ball(member).map(|ball| ball.id)))
            .filter(in_range).collect()
    };
    let mut timed = inputs.buffs.map(|buff| TimedRuntimeInput {
        receiver: RuntimeReceiverKey::Ship(source_ship),
        collection_id: buff.id,
        source: key,
        value: buff.value,
        expires_at_ms,
    });
    let mut count = 0;
    for index in 0..timed.len() {
        if timed[index].collection_id > 0 {
            timed[count] = timed[index];
            count += 1;
        }
    }
    let timed = &mut timed[..count];
    emit_command_burst_fx(s, source_ship, module, None, inputs.family, Value::Float(cycle_duration));
    for ship in &recipients {
        for input in &mut *timed { input.receiver = RuntimeReceiverKey::Ship(*ship); }
        s.land_runtime_inputs(timed);
        emit_command_burst_fx(s, *ship, module, Some(source_ship), inputs.family, Value::Float(cycle_duration));
    }
    Some(recipients.len() as i64)
}
