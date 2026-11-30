//! Accepted player assistance between ships and drones.
//! The evaluator reads the published preference and the borrowed SDE
//! `is_offensive`/`is_assistance` flags inside the system actor. Offensive
//! wins when both are set. It never loads a fit, takes a lock beyond the
//! existing Crimewatch state, classifies through the database or clones an
//! effect. NPC sources have no player preference and are left untouched.
//! Dynamic war/security invalidation of an already accepted activation
//! remains the shared legal-authority limitation; this module never adds a
//! recurring classify caller.
//! Registered positional weapons also supply their validated fitted range
//! contract when dogma omits a range column; this does not waive safety.

use super::{consequences::ConsequencePlan, control::SafetyLevel, safety, state};
use infinity_core::time::filetime_now;
use infinity_service::call::CallError;
use crate::space::combat_facts::CombatSource;
use crate::space::System;

fn flag_state(character: i64, now: i64) -> (bool, bool) {
    let st = state();
    let pilot = st.pilots.get(&character);
    (
        pilot.is_some_and(|pilot| pilot.criminal_until > now),
        pilot.is_some_and(|pilot| pilot.suspect_until > now),
    )
}

/// Packed `crimewatchSvc.py:438-451`: outside empire aid requires Full; in
/// empire a different owner's criminal target takes None, a suspect target
/// Partial and a clear target Full; helping your own ship is Full. There is
/// no engagement or retaliation waiver.
pub(super) fn assistance_assessment(owner: i64, target_owner: i64, at: i64) -> safety::Assessment {
    if owner == target_owner { return safety::Assessment { required: SafetyLevel::Full, consequence: safety::Consequence::None }; }
    let (criminal, suspect) = flag_state(target_owner, at);
    if criminal { safety::Assessment { required: SafetyLevel::None, consequence: safety::Consequence::Criminal } }
    else if suspect { safety::Assessment { required: SafetyLevel::Partial, consequence: safety::Consequence::Suspect } }
    else { safety::Assessment { required: SafetyLevel::Full, consequence: safety::Consequence::None } }
}

/// The one assistance rule used by admission and by the accepted hook: the
/// region decides first, then the target's owner and live flags.
fn assistance_required(empire: bool, owner: i64, target_owner: i64, at: i64) -> safety::Assessment {
    if !empire { return safety::Assessment { required: SafetyLevel::Full, consequence: safety::Consequence::None }; }
    assistance_assessment(owner, target_owner, at)
}

fn empire(system: &System) -> bool {
    system.sde().is_some_and(|sde| crate::services::crimewatch::empire_system(sde, system.system_id()))
}

fn highsec(system: &System) -> bool {
    system.sde().is_some_and(|sde| infinity_service::security::highsec_system(sde, system.system_id()))
}

fn capsule(system: &System, target: i64) -> bool {
    system.ball(target).and_then(|ball| system.sde().and_then(|sde| sde.types.get(ball.type_id)))
        .is_some_and(|ty| ty.group_id == Some(infinity_core::consts::GROUP_CAPSULE))
}

/// The preference a hostile action requires, from its actual region and
/// victim: outside empire Full; lawful in empire Full; illegal in high-sec
/// None (the ordinary CONCORD case); illegal in low-sec None for a capsule
/// and Partial for any other ship.
fn required_for_offensive(system: &System, target: i64, illegal: bool) -> Option<SafetyLevel> {
    if !empire(system) { return Some(SafetyLevel::Full); }
    if !illegal { return Some(SafetyLevel::Full); }
    if highsec(system) || capsule(system, target) { Some(SafetyLevel::None) } else { Some(SafetyLevel::Partial) }
}

/// The preference accepted assistance requires from the target's owner and
/// current flags. A target without a player owner uses the same Full rule as
/// a clear one.
fn required_for_assistance(system: &System, helper: i64, target: i64, at: i64) -> Option<SafetyLevel> {
    match system.combat_owner(target).filter(|owner| *owner > 0) {
        Some(owner) => Some(assistance_required(empire(system), helper, owner, at).required),
        None => Some(SafetyLevel::Full),
    }
}

/// The preference a new activation or repeat requires for its effect. `None`
/// means the effect carries neither flag and needs no check.
pub(crate) fn required_for_effect(system: &System, helper: i64, target: i64, effect_id: i64, illegal: bool) -> Option<SafetyLevel> {
    let effect = system.sde()?.dogma.effect(effect_id as i32)?;
    if effect.is_offensive {
        required_for_offensive(system, target, illegal)
    } else if effect.is_assistance {
        required_for_assistance(system, helper, target, filetime_now())
    } else {
        None
    }
}

/// The preference a newly admitted action requires before any new cost:
/// selected area members are classified and frozen by the caller, a targeted
/// hostile action reuses its activation classification, a delayed untargeted
/// range weapon uses its region and packed range metadata proof, and
/// assistance uses the recipient owner and live flags. Missing scene or
/// effect authority refuses instead of defaulting to a legal action.
pub(crate) fn required_for_admission(system: &System, helper: i64, target: Option<i64>, effect_id: i64, illegal: bool) -> Result<Option<SafetyLevel>, crate::space::combat_facts::Refusal> {
    let Some(sde) = system.sde() else { return Err(crate::space::combat_facts::Refusal::SafetyUnavailable); };
    let Some(effect) = sde.dogma.effect(effect_id as i32) else { return Err(crate::space::combat_facts::Refusal::SafetyUnavailable); };
    if effect.is_offensive {
        match target.filter(|id| *id > 0) {
            Some(id) => Ok(required_for_offensive(system, id, illegal)),
            None => required_for_untargeted(system, effect),
        }
    } else if effect.is_assistance {
        Ok(target.filter(|id| *id > 0).and_then(|id| required_for_assistance(system, helper, id, filetime_now())))
    } else {
        Ok(None)
    }
}

/// A delayed untargeted range weapon proves its future victims by region and
/// its packed range metadata or the registered positional catalogue's fitted
/// range contract. The positional entry already validated the resident range
/// and point aim. Effective security restrictions already ran at activation:
/// outside empire the lawful proof stands; inside empire a published None
/// is still required before any cost. Missing scene security or unregistered
/// range authority refuses rather than assuming universal legality.
fn required_for_untargeted(system: &System, effect: &infinity_sde::dogma::Effect) -> Result<Option<SafetyLevel>, crate::space::combat_facts::Refusal> {
    let Some(sde) = system.sde() else { return Err(crate::space::combat_facts::Refusal::SafetyUnavailable); };
    let Some(security) = sde.map.system(system.system_id()).and_then(|row| row.security) else {
        return Err(crate::space::combat_facts::Refusal::SafetyUnavailable);
    };
    if security <= 0.0 { return Ok(Some(SafetyLevel::Full)); }
    if effect.range_attribute_id.or_else(|| sde.super_weapons.fitted_range_attribute(effect.effect_id)).is_some() {
        return Ok(Some(SafetyLevel::None));
    }
    Err(crate::space::combat_facts::Refusal::SafetyUnavailable)
}

/// Map one actor-side refusal to the single player-visible service error.
pub(crate) fn safety_error(system: i64, refusal: crate::space::combat_facts::Refusal) -> CallError {
    crate::services::combat::damage::fact_refusal(system, refusal)
        .unwrap_or_else(|| CallError::Internal(anyhow::anyhow!("safety refusal: {refusal:?}")))
}

/// Prepare the helper's inherited deadlines for one accepted assistance by
/// its combat source. `None` means the effect is not player assistance, the
/// source has no player owner, or the target is the helper's own ship.
pub(crate) fn prepare_in_actor(system: &System, source: &CombatSource, target: i64, at: i64) -> Result<Option<ConsequencePlan>, crate::space::combat_facts::Refusal> {
    let Some(effect_id) = source.effect_id else { return Ok(None); };
    if source.source_is_npc || system.is_npc(source.entity.item_id) { return Ok(None); }
    let Some(helper) = system.combat_owner(source.entity.item_id).filter(|owner| *owner > 0) else { return Ok(None); };
    prepare_effect_in_actor(system, helper, source.entity.item_id, target, effect_id, at)
}

/// The effect-id form used by repair, capacitor and projection. A source with
/// no player owner, an NPC source and an offensive effect all yield `None`;
/// accepted assistance yields the frozen plan.
pub(crate) fn prepare_effect_in_actor(system: &System, character: i64, source: i64, target: i64, effect_id: i64, at: i64) -> Result<Option<ConsequencePlan>, crate::space::combat_facts::Refusal> {
    if character <= 0 || system.is_npc(source) { return Ok(None); }
    let Some(effect) = system.sde().and_then(|sde| sde.dogma.effect(effect_id as i32)) else { return Ok(None); };
    if effect.is_offensive || !effect.is_assistance { return Ok(None); }
    prepare_assistance_in_actor(system, character, target, at)
}

/// Assistance without an effect id: used by a drone capacitor guard whose
/// effect is known to be assistance at its construction site.
pub(crate) fn prepare_assistance_in_actor(system: &System, helper: i64, target: i64, at: i64) -> Result<Option<ConsequencePlan>, crate::space::combat_facts::Refusal> {
    if helper <= 0 { return Ok(None); }
    let Some(target_owner) = system.combat_owner(target).filter(|owner| *owner > 0) else { return Ok(None); };
    if target_owner == helper { return Ok(None); }
    let assessment = assistance_required(empire(system), helper, target_owner, at);
    let level = safety::current(helper)?;
    safety::check(level, assessment.required)?;
    Ok(Some(ConsequencePlan::inherit(helper, target_owner, at)))
}

/// Assess every frozen member of the selected union before irreversible
/// payment. One unsafe victim refuses the whole union; callers must not drop
/// that victim and continue.
pub(crate) fn selected_union(system: &System, character: i64, effect_id: i64, selected: &[(i64, Option<i64>, Option<u64>, bool)]) -> Result<(), crate::space::combat_facts::Refusal> {
    if selected.is_empty() { return Ok(()); }
    let level = safety::current(character)?;
    for (id, _, _, illegal) in selected {
        if let Some(required) = required_for_effect(system, character, *id, effect_id, *illegal) {
            safety::check(level, required)?;
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
