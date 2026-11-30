//! Transient fighter slot orders and immutable callback fences.
//! `fightersSvc` addresses three independent slots; durable charges remain in
//! the squadron's member health authority and use its ordinary checkpoint.
//! Orders and offensive timers are deliberately not restored after restart.

use std::sync::Arc;
use crate::services::effects::projection::ProjectionSource;
use crate::lua::content::fighters::Slot;
use crate::space::{System, combat::CombatPhase};
use infinity_core::vector::V3;
use crate::space::combat::squadron::Entry;

/// `fighters.GetEffectRepeatCountForAbility`: ordinary uncharged repeat budget.
const ABILITY_REPEAT_LIMIT: u16 = 1000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target { SelfOnly, Item(i64), Point(V3) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fence {
    pub source: i64,
    pub slot: u8,
    pub generation: u64,
    pub membership: u64,
    pub installation: u64,
    pub controller: i64,
    pub controller_membership: u64,
    pub owner: i64,
    pub control_epoch: u64,
    pub target: Option<(i64, u64)>,
}

#[derive(Clone, Debug)]
pub(crate) struct Order {
    pub fence: Fence,
    pub target: Target,
    pub entry: Arc<Entry>,
    pub started: bool,
    pub cycle_started: bool,
    pub started_at: i64,
    pub duration_ms: f64,
    pub remaining_cycles: u16,
    pub stop: Arc<std::sync::atomic::AtomicBool>,
    pub manual_navigation: bool,
}

/// Stack-local native admission preimage. Consume in this same actor turn.
pub(crate) struct EffectStart {
    fence: Fence,
    revision: u64,
    next_revision: u64,
    at: i64,
    duration_ms: f64,
    payment: EffectPayment,
}

enum EffectPayment {
    AlreadyStarted,
    First(crate::space::combat::squadron::SlotExpenditure),
    Repeat(super::resources::SlotProjection),
}

impl Order {
    pub(crate) fn spec(&self) -> &Slot { &self.entry.slots[usize::from(self.fence.slot)] }
}

impl Fence {
    pub(crate) fn valid(self, s: &System) -> bool {
        s.ball(self.source).is_some_and(|ball| self.valid_body(s, ball))
    }

    /// Destiny command guards receive their temporarily removed source ball.
    /// They validate that same body rather than looking up a nonexistent copy.
    pub(crate) fn valid_body(self, s: &System, source: &crate::space::Ball) -> bool {
        let Some(control) = s.controlled_craft.get(&self.source) else { return false };
        let Some((squadron, _, membership)) = s.installed_squadron(self.source) else { return false };
        source.id == self.source && membership == self.membership && squadron.installation() == Some(self.installation)
            && squadron.live() > 0
            && squadron.orders[usize::from(self.slot)].as_ref().is_some_and(|order|
                order.fence == self && !order.stop.load(std::sync::atomic::Ordering::Relaxed))
            && control.controller == Some(self.controller) && control.controller_owner == Some(self.owner)
            && source.owner_id == self.owner && control.control_epoch == self.control_epoch
            && s.combat_membership_generation(self.controller) == Some(self.controller_membership)
            && s.pilot_ball(self.owner).is_some_and(|ball| ball.id == self.controller && ball.cloak == 0 && ball.mode != crate::space::MODE_WARP)
            && s.combat_phase(self.source) == Some(CombatPhase::Live)
            && s.combat_phase(self.controller) == Some(CombatPhase::Live)
            && !s.fighter_recall.contains_key(&self.source)
            && s.controlled_craft.get(&self.source).and_then(|record| record.contact_token()).is_none()
            && source.cloak == 0 && source.mode != crate::space::MODE_WARP
            && self.target.is_none_or(|(target, incarnation)| {
                s.combat_membership_generation(target) == Some(incarnation)
                    && s.visible_to(self.owner, target)
                    && crate::services::combat::targeting_charges::targets_of(self.owner).contains(&target)
                    && !crate::services::combat::jamming::is_jammed(self.source, s.now_ms())
                    && !crate::services::combat::jamming::is_jammed(self.controller, s.now_ms())
                    && s.ball(target).is_some_and(|ball| ball.cloak == 0 && ball.mode != crate::space::MODE_WARP)
            })
    }
}

impl System {
    /// ECM interrupts item-targeted slots only. A carrier jam also interrupts
    /// its dependants; self propulsion/evasion remain independent.
    pub(crate) fn fighter_jammed(&mut self, target: i64) {
        let sources: Vec<i64> = self.actor_combat.iter().filter_map(|(&source, record)|
            record.health.squadron().filter(|squadron| squadron.orders.iter().flatten()
                .any(|order| order.fence.target.is_some()
                    && (source == target || order.fence.controller == target))).map(|_| source)).collect();
        for source in sources {
            let slots: [bool; 3] = self.installed_squadron(source).map_or([false; 3], |(squadron, _, _)|
                std::array::from_fn(|slot| squadron.orders[slot].as_ref().is_some_and(|order| order.fence.target.is_some())));
            for (slot, targeted) in slots.into_iter().enumerate() {
                if targeted { self.stop_fighter_slot(source, slot as u8); }
            }
        }
    }

    pub(crate) fn fighter_mwd_blocked(&self, source: i64) -> bool {
        use crate::services::effects::{EffectKind, JammingType};
        let effective = self.actor_combat.get(&source).is_some_and(|record|
            record.fit.dogma.value(record.fit_key, infinity_core::consts::dogma::ATTR_WARP_SCRAMBLE_STATUS) > 0.0);
        effective && self.projections.get(&source).is_some_and(|entries| entries.iter().any(|projection|
            matches!(projection.kind, EffectKind::Projected { jamming: JammingType::Scramble })))
    }

    pub(crate) fn withdraw_blocked_fighter_mwd(&mut self, source: i64) {
        if !self.fighter_mwd_blocked(source) { return; }
        let slots: Option<[Option<u8>; 3]> = self.installed_squadron(source).map(|(squadron, _, _)|
            std::array::from_fn(|slot| squadron.orders[slot].as_ref().and_then(|order|
                (order.spec().effect_id == infinity_core::consts::dogma::EFFECT_EXCLUDED_6441).then_some(slot as u8))));
        if let Some(slots) = slots {
            for slot in slots.into_iter().flatten() { self.stop_fighter_slot(source, slot); }
        }
    }

    pub(crate) fn fighter_order(&self, fence: Fence) -> Option<Order> {
        if !fence.valid(self) { return None; }
        self.installed_squadron(fence.source)?.0.orders[usize::from(fence.slot)].clone()
    }

    pub(crate) fn fighter_point_aligned(&self, source: i64, point: V3) -> bool {
        self.sample_position(source).zip(self.heading(source)).is_some_and(|(position, heading)|
            crate::space::warp::directions_aligned(crate::space::sub(point, position), heading, 1.0))
    }

    /// One navigation decision per slot phase, not a per-hit scan. Manual
    /// movement owns navigation; the lowest targeted slot wins otherwise.
    pub(crate) fn fighter_ability_in_range(&mut self, order: &Order) -> Option<bool> {
        use infinity_sde::dogma::python_effects::fighters as operands;
        let fence = order.fence;
        if let Target::Point(point) = order.target {
            let position = self.sample_position(fence.source)?;
            if crate::space::len(crate::space::sub(point, position)) <= 0.0 { return None; }
            let ready = self.fighter_point_aligned(fence.source, point);
            if !ready && !order.manual_navigation {
                self.command(fence.source, move |ball, stamp, s| {
                    if !fence.valid_body(s, ball) || !ball.goto_point(point) { return Vec::new(); }
                    ball.set_speed_fraction(1.0);
                    vec![crate::space::event(stamp, "GotoPoint", vec![marshal::Value::Int(fence.source),
                        marshal::Value::Float(point[0]), marshal::Value::Float(point[1]), marshal::Value::Float(point[2])]),
                        crate::space::event(stamp, "SetSpeedFraction", vec![marshal::Value::Int(fence.source), marshal::Value::Float(1.0)])]
                });
            }
            return Some(ready);
        }
        let Target::Item(target) = order.target else { return Some(true) };
        let effect = order.spec().effect_id;
        let profile = operands::profile(effect);
        let range_attribute = if effect == infinity_core::consts::dogma::EFFECT_EXCLUDED_6554 {
            operands::KAMIKAZE_RANGE
        } else { profile?.optimal? };
        let (optimal, falloff) = self.with_combat_fit(fence.source, |fit, key, _| (
            fit.dogma.value(key, range_attribute), profile.and_then(|profile| profile.falloff)
                .map_or(0.0, |attribute| fit.dogma.value(key, attribute)),
        ))?;
        if !optimal.is_finite() || optimal < 0.0 || !falloff.is_finite() || falloff < 0.0 { return None; }
        let (source, victim) = self.ball(fence.source).zip(self.ball(target))?;
        let centre = crate::space::dist(source.position_at(self.now_ms()), victim.position_at(self.now_ms()));
        let radii = f64::from(source.radius) + f64::from(victim.radius);
        let gap = (centre - radii).max(0.0);
        let ready = crate::services::effects::range::range_multiplier(gap, optimal, falloff) > 0.0;
        let follow_range = (optimal + radii) as f32;
        let owns_navigation = self.installed_squadron(fence.source)?.0.orders[..usize::from(fence.slot)]
            .iter().flatten().all(|other| other.fence.target.is_none() || other.manual_navigation);
        if !order.manual_navigation && owns_navigation && gap > optimal && follow_range.is_finite()
            && (source.follow_id != target || source.follow_range != follow_range) {
            self.command(fence.source, move |ball, stamp, s| {
                if !fence.valid_body(s, ball) { return Vec::new(); }
                let Some(target_ball) = s.ball(target) else { return Vec::new() };
                if !ball.follow_ball(target_ball, follow_range) { return Vec::new(); }
                ball.set_speed_fraction(1.0);
                vec![crate::space::event(stamp, "FollowBall", vec![marshal::Value::Int(fence.source),
                    marshal::Value::Int(target), marshal::Value::Float(f64::from(follow_range))]),
                    crate::space::event(stamp, "SetSpeedFraction", vec![marshal::Value::Int(fence.source), marshal::Value::Float(1.0)])]
            });
        }
        Some(ready)
    }

    /// Admit a slot without paying for a possibly unsuccessful first effect.
    /// The actor owns the order before a worker or timer can observe it.
    pub(crate) fn activate_fighter(
        &mut self, identity: infinity_service::identity::Identity, source: i64,
        slot: u8, target: Target,
    ) -> Option<Fence> {
        let controller = identity.ship_id?;
        if identity.system_id != Some(self.system_id()) || identity.station_id.is_some() || slot >= 3 { return None; }
        let control = self.control_snapshot(source)?;
        let (squadron, _, membership) = self.installed_squadron(source)?;
        if control.owner != identity.char_id || control.controller != Some(controller)
            || control.controller_owner != Some(identity.char_id) || squadron.orders[usize::from(slot)].is_some() { return None; }
        let entry = squadron.checkpoint_authority();
        let spec = entry.slots.get(usize::from(slot))?;
        if spec.slot != i16::from(slot) { return None; }
        match (spec.target_mode.as_str(), target) {
            ("untargeted", Target::SelfOnly) => {}
            ("itemTargeted", Target::Item(id)) if id != source && id != controller => {}
            ("pointTargeted", Target::Point(point)) if point.iter().all(|value| value.is_finite()) => {}
            _ => return None,
        }
        let now = infinity_core::time::filetime_now();
        let resources = super::resources::project_slot(spec, squadron.checkpointable()
            .filter_map(|member| member.slots[usize::from(slot)].as_ref()), now).ok()?;
        if resources.remaining == Some(0) || resources.cooldown.is_some() { return None; }
        let sde = self.sde()?;
        if spec.disallow_high_sec && infinity_service::security::highsec_system(sde, self.system_id())
            || spec.disallow_low_sec && crate::services::crimewatch::empire_system(sde, self.system_id())
                && !infinity_service::security::highsec_system(sde, self.system_id()) { return None; }
        let fence = Fence {
            source, slot, generation: crate::space::targeting::next_generation(),
            membership, installation: squadron.installation()?, controller,
            controller_membership: self.combat_membership_generation(controller)?,
            owner: identity.char_id, control_epoch: control.control_epoch,
            target: match target { Target::Item(id) => Some((id, self.combat_membership_generation(id)?)), _ => None },
        };
        self.actor_combat.get_mut(&source)?.health.squadron_mut()?.orders[usize::from(slot)] =
            Some(Order { fence, target, remaining_cycles: if spec.charges.is_some() || spec.cooldown_seconds.is_some() { 1 } else { ABILITY_REPEAT_LIMIT },
                entry, started: false, cycle_started: false, started_at: 0, duration_ms: 0.0,
                manual_navigation: false, stop: Arc::new(std::sync::atomic::AtomicBool::new(false)) });
        if !fence.valid(self) { self.cancel_fighter_admission(fence); return None; }
        let stop = self.installed_squadron(source)?.0.orders[usize::from(slot)].as_ref()?.stop.clone();
        let key = ProjectionSource::Fighter { squadron: source, slot };
        if !self.begin_fx_activation(key, source, fence.target.map(|(target, _)| target), stop) {
            self.cancel_fighter_admission(fence);
            return None;
        }
        Some(fence)
    }

    /// Roll back a refused admission before a worker can own it. There has
    /// been no client-visible start and no member resource mutation.
    pub(crate) fn cancel_fighter_admission(&mut self, fence: Fence) {
        let order = self.actor_combat.get_mut(&fence.source).and_then(|record| record.health.squadron_mut())
            .and_then(|squadron| {
                let current = squadron.orders[usize::from(fence.slot)].as_ref()?;
                if current.fence != fence || current.started { return None; }
                squadron.orders[usize::from(fence.slot)].take()
            });
        if let Some(order) = order {
            order.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            self.retire_fx_activation(ProjectionSource::Fighter { squadron: fence.source, slot: fence.slot }, &order.stop);
        }
    }

    pub(crate) fn deactivate_fighter(&mut self, identity: infinity_service::identity::Identity, source: i64, slot: u8) -> bool {
        if slot >= 3 || identity.system_id != Some(self.system_id()) || identity.station_id.is_some() || self.installed_squadron(source).is_none() { return false; }
        let Some(control) = self.control_snapshot(source) else { return false };
        if control.owner != identity.char_id || control.controller != identity.ship_id
            || control.controller_owner != Some(identity.char_id) { return false; }
        self.stop_fighter_slot(source, slot);
        true
    }

    pub(crate) fn stop_fighter_slot(&mut self, source: i64, slot: u8) {
        if slot >= 3 { return; }
        let order = self.actor_combat.get_mut(&source).and_then(|record| record.health.squadron_mut())
            .and_then(|squadron| squadron.orders[usize::from(slot)].take());
        let Some(order) = order else { return };
        self.retire_fx_activation(ProjectionSource::Fighter { squadron: source, slot }, &order.stop);
        order.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.remove_projection(crate::services::effects::projection::ProjectionSource::Fighter { squadron: source, slot });
        // Retire queued admission silently; only a published start owns a stop notice.
        if order.started {
            self.notify_pilot(order.fence.owner, "OnFighterAbilitySlotDeactivated",
                vec![marshal::Value::Int(source), marshal::Value::Int(i64::from(slot)), marshal::Value::None]);
        }
    }

    pub(crate) fn stop_fighter_abilities(&mut self, source: i64) {
        for slot in 0..3 { self.stop_fighter_slot(source, slot); }
    }

    /// A stale worker must not retire a replacement order in the same slot.
    pub(crate) fn stop_fighter_order(&mut self, fence: Fence) {
        if self.installed_squadron(fence.source).is_some_and(|(squadron, _, _)|
            squadron.orders[usize::from(fence.slot)].as_ref().is_some_and(|order| order.fence == fence)) {
            self.stop_fighter_slot(fence.source, fence.slot);
        }
    }

    /// Check complete source/resource authority before invoking a native action.
    /// This is read-only; rejected native actions simply discard the preimage.
    pub(crate) fn prepare_fighter_effect(&mut self, fence: Fence, duration_ms: f64) -> Option<EffectStart> {
        if !fence.valid(self) || !duration_ms.is_finite() || duration_ms <= 0.0 { return None; }
        let at = self.combat_fact_time();
        let record = self.actor_combat.get(&fence.source)?;
        let squadron = record.health.squadron()?;
        let order = squadron.orders[usize::from(fence.slot)].as_ref()?;
        let first = !order.started;
        let next_revision = record.revision.checked_add(u64::from(first))?;
        let payment = if order.cycle_started {
            EffectPayment::AlreadyStarted
        } else {
            if order.remaining_cycles == 0 { return None; }
            if first {
                EffectPayment::First(squadron.prepare_expend_slot(fence.slot, at)?)
            } else {
                let index = usize::from(fence.slot);
                if squadron.checkpointable().any(|member| member.slots[index].is_none()) { return None; }
                EffectPayment::Repeat(super::resources::project_slot(order.spec(),
                    squadron.checkpointable().filter_map(|member| member.slots[index].as_ref()), at).ok()?)
            }
        };
        Some(EffectStart { fence, revision: record.revision, next_revision, at, duration_ms, payment })
    }

    /// The native action accepted the prepared turn. In particular its target
    /// may now be dead: never reauthorize against that already changed target.
    pub(crate) fn commit_fighter_effect(&mut self, start: EffectStart) {
        let EffectStart { fence, revision, next_revision, at, duration_ms, payment } = start;
        if matches!(&payment, EffectPayment::AlreadyStarted) { return; }
        let record = self.actor_combat.get_mut(&fence.source).expect("same-turn fighter source");
        assert!(record.revision >= revision, "same-turn fighter resource preimage");
        let squadron = record.health.squadron_mut().expect("same-turn fighter health");
        assert_eq!(squadron.orders[usize::from(fence.slot)].as_ref().map(|order| order.fence), Some(fence));
        let resources = match payment {
            EffectPayment::First(payment) => squadron.commit_expend_slot(payment),
            EffectPayment::Repeat(resources) => resources,
            EffectPayment::AlreadyStarted => unreachable!(),
        };
        let order = squadron.orders[usize::from(fence.slot)].as_mut().expect("same-turn fighter order");
        order.started = true;
        order.cycle_started = true;
        order.started_at = at;
        order.duration_ms = duration_ms;
        order.remaining_cycles -= 1;
        // A native self-effect can already have rebased this source's HP.
        // No checkpoint interleaves this actor turn: one dirty revision covers both.
        record.revision = record.revision.max(next_revision);
        self.notify_pilot(fence.owner, "OnFighterAbilitySlotActivated",
            active_args(fence.source, fence.slot, resources, at, duration_ms));
        self.publish_fighter_effect(fence, duration_ms);
    }

    pub(crate) fn next_fighter_cycle(&mut self, fence: Fence) -> bool {
        if !fence.valid(self) { return false; }
        if self.installed_squadron(fence.source).is_none_or(|(squadron, _, _)|
            squadron.orders[usize::from(fence.slot)].as_ref().is_none_or(|order| order.remaining_cycles == 0)) { return false; }
        let Some(order) = self.actor_combat.get_mut(&fence.source).and_then(|record| record.health.squadron_mut())
            .and_then(|squadron| squadron.orders[usize::from(fence.slot)].as_mut()) else { return false };
        order.cycle_started = false;
        true
    }

    /// Reconnect projects the currently owned orders, never reactivates them.
    pub(crate) fn fighter_active_replay(&self, owner: i64, controller: i64) -> Result<Vec<Vec<marshal::Value>>, &'static str> {
        let now = infinity_core::time::filetime_now();
        let mut replay = Vec::new();
        for (&source, record) in &self.actor_combat {
            let Some(squadron) = record.health.squadron() else { continue };
            for order in squadron.orders.iter().flatten().filter(|order|
                order.fence.owner == owner && order.fence.controller == controller && order.started && order.fence.valid(self)) {
                let resources = super::resources::project_slot(order.spec(), squadron.checkpointable()
                    .filter_map(|member| member.slots[usize::from(order.fence.slot)].as_ref()), now)?;
                replay.push(active_args(source, order.fence.slot, resources, order.started_at, order.duration_ms));
            }
        }
        Ok(replay)
    }

    fn publish_fighter_effect(&mut self, fence: Fence, duration_ms: f64) {
        use crate::space::system::presentation::{FxRetention, ModuleFx};
        use infinity_core::consts::dogma::*;
        let Some(order) = self.fighter_order(fence) else { return };
        let Some(source_type) = self.ball(fence.source).map(|ball| ball.type_id) else { return };
        let Some(effect) = self.sde().and_then(|sde| sde.dogma.effect(order.spec().effect_id)) else { return };
        let Some(guid) = effect.guid.as_deref().and_then(|guid| guid.split(',').next()).filter(|guid| !guid.is_empty()) else { return };
        let module = if matches!(order.spec().effect_id, EFFECT_EXCLUDED_6431 | EFFECT_EXCLUDED_6465)
            && guid == "effects.Laser" {
            crate::space::FxModule::FighterWeaponSlot { slot: fence.slot, type_id: source_type }
        } else {
            crate::space::FxModule::Item { item: Some(fence.source), type_id: source_type }
        };
        let fx = ModuleFx {
            module,
            guid: guid.to_owned(), charge: None, offensive: fence.target.is_some(),
            duration_ms, repeat: 0,
            graphic_info: marshal::Value::dict([("abilitySlotID", marshal::Value::Int(i64::from(fence.slot)))]),
        };
        let retention = if matches!(order.spec().effect_id,
            EFFECT_EXCLUDED_6465 | EFFECT_EXCLUDED_6431 | EFFECT_EXCLUDED_6485 | EFFECT_EXCLUDED_6554) {
            FxRetention::Transient
        } else { FxRetention::Current };
        self.publish_module_fx(ProjectionSource::Fighter { squadron: fence.source, slot: fence.slot },
            &order.stop, fx, true, retention);
    }
}

/// A committed cohort's accepted terminal hit has no surviving order or charge
/// tuple to mutate. Publish its native start/end pair without reauthorizing it.
pub(crate) fn notify_terminal_ability(system: &mut System, fence: Fence, at: i64, duration_ms: f64) {
    system.notify_pilot(fence.owner, "OnFighterAbilitySlotActivated",
        active_args(fence.source, fence.slot, super::resources::SlotProjection { remaining: None, cooldown: None }, at, duration_ms));
    system.notify_pilot(fence.owner, "OnFighterAbilitySlotDeactivated",
        vec![marshal::Value::Int(fence.source), marshal::Value::Int(i64::from(fence.slot)), marshal::Value::None]);
}

fn active_args(source: i64, slot: u8, resources: super::resources::SlotProjection, at: i64, duration_ms: f64) -> Vec<marshal::Value> {
    use marshal::Value;
    let cooldown = resources.cooldown.map_or(Value::None, |cooldown|
        Value::tuple([Value::Int(cooldown.started_at), Value::Int(cooldown.ends_at)]));
    vec![Value::Int(source), Value::Int(i64::from(slot)), resources.remaining.map_or(Value::None, Value::Int),
        Value::Int(at), Value::Float(duration_ms), cooldown]
}
