//! Fixed-capacity controlled-player action slots sharing the combat fact key budget.
//! Only checkpoint conversion allocates DTOs; actor admission precedes effects.
//! Each reserved target commits once with all layers; raw binary64 bits retain
//! exact action amounts without duplicating the aggregate's fixed-word sums.
use super::*;
use crate::lua::events::combat::{CombatAction, CombatActionKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ActionKey {
    pub kind: Kind, pub source: SourceKey, pub target: CombatEntity,
    pub slice: u64, pub epoch: u64, pub boundary_at: i64,
}
pub(super) struct ActionSlot {
    pub key: ActionKey, pub settlement: SettlementId, pub at: i64,
    pub amount_bits: [u64; 3], pub accepted: bool, pub released: bool, pub batch: Option<u64>,
}
pub(super) struct CapturedActions {
    key: ActionKey, actions: Vec<CombatAction>, ordinal: i64,
}
impl CombatFacts {
    pub(super) fn reserve_action(&mut self, source: CombatSource, target: CombatEntity, kind: Kind, at: i64) -> usize {
        let boundary = self.boundaries.current(source.actual_actor_character, target.character_id);
        let slot = ActionSlot {
            key: ActionKey { kind, source: SourceKey::from(source), target, slice: self.next_slice, epoch: boundary.epoch, boundary_at: boundary.at },
            settlement: SettlementId { source_instance: source.activation, generation: u64::from_be_bytes(source.activation[8..].try_into().expect("fixed activation")), sequence: source.sequence, target_id: target.item_id, target_incarnation: target.incarnation },
            at, amount_bits: [0; 3], accepted: false, released: false, batch: None,
        };
        let index = if let Some(index) = self.free_actions.pop() { self.action_slots[index] = Some(slot); index }
            else { self.action_slots.push(Some(slot)); self.action_slots.len() - 1 };
        self.live_key_count += 1;
        index
    }
    pub(super) fn release_action(&mut self, index: usize) {
        if self.action_slots[index].take().is_some() {
            self.free_actions.push(index);
            self.live_key_count -= 1;
        }
    }
    pub(super) fn capture_actions(&mut self, batch: u64, first_ordinal: usize, count: usize) -> Vec<CapturedActions> {
        let mut groups: Vec<CapturedActions> = Vec::with_capacity(count);
        let mut indices = HashMap::<ActionKey, usize>::with_capacity(count);
        for slot in self.action_slots.iter_mut().flatten() {
            if !slot.accepted || !slot.released || slot.batch.is_some() { continue; }
            let action = CombatAction { settlement: slot.settlement, occurred_at: slot.at,
                amounts: slot.amount_bits.map(|bits| infinity_core::binary_amount::BinaryAmount::from_f64(f64::from_bits(bits)).expect("validated actor action amount")) };
            if let Some(&index) = indices.get(&slot.key) { groups[index].actions.push(action); }
            else {
                let index = groups.len();
                indices.insert(slot.key, index);
                groups.push(CapturedActions { key: slot.key, actions: vec![action], ordinal: (first_ordinal + index) as i64 });
            }
            slot.batch = Some(batch);
        }
        groups
    }
    pub(super) fn ack_actions(&mut self, batch: u64) {
        for index in 0..self.action_slots.len() {
            if self.action_slots[index].as_ref().is_some_and(|slot| slot.batch == Some(batch)) { self.release_action(index); }
        }
    }
}
impl CapturedFacts {
    pub(super) fn action_events(&self) -> impl Iterator<Item = capture::CapturedEvent> + '_ {
        self.actions.iter().map(|group| {
            let key = group.key;
            let source = key.source;
            capture::CapturedEvent {
                identity: capture::CapturedIdentity { runtime_epoch: self.runtime_epoch, system_id: self.system_id, batch: self.batch, ordinal: group.ordinal, slice: key.slice },
                ordinal: group.ordinal,
                event: GameEvent::CombatActionsApplied {
                    char_id: source.actor, context: source.context, source: source.entity, target: key.target,
                    module_id: source.module_id, weapon_type_id: source.weapon_type_id, effect_id: source.effect_id,
                    action_kind: match key.kind { Kind::Damage => CombatActionKind::Damage, Kind::RemoteRepair => CombatActionKind::RemoteRepair },
                    slice: key.slice, qualification_epoch: key.epoch, boundary_at: key.boundary_at, actions: group.actions.clone(),
                },
            }
        })
    }
}
use crate::lua::events::GameEvent;
