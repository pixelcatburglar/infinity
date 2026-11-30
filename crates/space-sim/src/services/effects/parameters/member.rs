//! Per-member effect input capture and consumption of admitted costs.
//! Mirrors dogma/effects/environment.py using resident fitting inputs.
//! Charge and pre-cost slots remain owned by each member. This module
//! does not load the database or execute the captured effects.

use super::*;

impl MemberInputs {
    /// Take this round's admitted finite use and resident charge identity for
    /// the consume; a member without either is an ordinary refusal.
    pub(crate) fn take_charge(&mut self) -> (Option<LoadedPermit>, Option<ChargeToken>) {
        (self.permit.take(), self.charge_token)
    }
    /// Take the worker reserved before this round's costs. The slot is empty
    /// again before the next capture reuses this member.
    pub(crate) fn take_pre_cost(&mut self) -> Option<super::super::space_source::PreparedCombatAttempt> {
        self.pre_cost.take()
    }
}

/// The captured payload of one cycle member; `existing` keeps the projection
/// operand buffers of a repeating cycle. `token` is the charge identity this
/// same capture assigned to the member.
pub(super) fn member_packet(fit: &Fit, cycle: &Cycle, module: &Module, token: Option<ChargeToken>, existing: MemberPacket) -> Result<MemberPacket, CallError> {
    let key = Key::Module(module.id);
    Ok(match cycle.effect.kind {
        EffectKind::Turret => MemberPacket::Turret(module_turret(&fit.dogma, module, &cycle.effect, direct_damage_weapon(&fit.dogma, module, &cycle.effect))),
        EffectKind::Missile if cycle.effect.festival.is_some() || super::super::festival::launcher_in_scope(fit.dogma.sde(), module.type_id) => {
            let admission = cycle.effect.festival.ok_or_else(|| CallError::Internal(anyhow::anyhow!("festival launcher captured without admission")))?;
            let flight = admission.capture(&fit.dogma, module, token)?;
            MemberPacket::Festival(flight)
        }
        EffectKind::Missile => MemberPacket::Missile(module_missile(&fit.dogma, module)),
        EffectKind::Smartbomb => MemberPacket::Smartbomb(area(&fit.dogma, key)),
        EffectKind::Bomb => MemberPacket::Bomb(bomb(&fit.dogma, module)),
        EffectKind::Vorton => MemberPacket::Vorton(vorton(&fit.dogma, module)),
        EffectKind::Projected { .. } => {
            let charge_type = fit.dogma.source_type(Key::Charge(module.id));
            let mut inputs = match existing {
                MemberPacket::Projected(inputs) => inputs,
                _ => Arc::new(ProjectionInputs {
                    ranges: ranges(&fit.dogma, key, &cycle.effect),
                    charge_type: None,
                    module_values: Vec::new(),
                    charge_values: Vec::new(),
                    resistance_attribute: resistance_attribute(&fit.dogma, key, &cycle.effect),
                }),
            };
            // The buffer is uniquely owned at capture: a cloned handle kept
            // elsewhere is a holder-lifetime bug, not a reason to copy operands.
            let Some(inner) = Arc::get_mut(&mut inputs) else {
                return Err(CallError::Internal(anyhow::anyhow!("projection operand buffer is not uniquely owned")));
            };
            fill_projection(&fit.dogma, key, &cycle.effect, charge_type, inner);
            MemberPacket::Projected(inputs)
        }
        _ => MemberPacket::None,
    })
}
