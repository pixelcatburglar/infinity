use super::*;
use crate::lua::events::{combat::CombatEntity}; use infinity_service::facts::{FactContext, FactOrigin};
use crate::space::combat_facts::CombatSource;
use infinity_core::binary_amount::ExactBinarySum;

fn entity(item_id: i64) -> CombatEntity {
    CombatEntity { item_id, type_id: 1, incarnation: [item_id as u8; 16], character_id: None,
        corporation_id: None, alliance_id: None, faction_id: None }
}
fn pending() -> PendingDamage {
    let source = CombatSource { actual_actor_character: None, entity: entity(1), source_is_npc: true,
        controller_assembly_id: None,
        npc_security_multiplier: None, controller_incarnation: None, context: FactContext { corporation_id: None, alliance_id: None,
            faction_id: None, ship_id: None, ship_type_id: None, system_id: Some(7), station_id: None,
            origin: FactOrigin::Natural }, module_id: None, effect_id: None, weapon_type_id: None,
        activation: [4; 16], sequence: 9 };
    let mut amounts = std::array::from_fn(|_| ExactBinarySum::default());
    assert!(amounts[0].try_add(1.0));
    assert!(amounts[2].try_add(2.0));
    PendingDamage { settlement: SettlementId { source_instance: source.activation, generation: u64::from_be_bytes(source.activation[8..].try_into().unwrap()), sequence: 9,
        target_id: 2, target_incarnation: [2; 16] }, source, target: entity(2), occurred_at: 10,
        amounts, slice: 3, qualification_epoch: 5, boundary_at: 10 }
}

#[test]
fn lethal_layers_are_frozen_and_retry_stable() {
    let mut damage = pending();
    damage.source.actual_actor_character = Some(3);
    damage.source.source_is_npc = false;
    let mut first: Outbox = Outbox::default();
    let mut second: Outbox = Outbox::default();
    damage.append(&mut first);
    damage.append(&mut second);
    let (_, first) = crate::db::outbox::tests::split(first);
    let (_, second) = crate::db::outbox::tests::split(second);
    assert_eq!(serde_json::to_value(&first).unwrap(), serde_json::to_value(&second).unwrap());
    assert_eq!(first.len(), 3);
    let GameEvent::CombatActionsApplied { actions, qualification_epoch, .. } = &first[0] else { panic!("complete lethal action expected") };
    assert_eq!(*qualification_epoch, 5);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].settlement, damage.settlement);
    assert_eq!(actions[0].amounts, std::array::from_fn(|index| damage.amounts[index].to_amount()));
    for event in first.into_iter().skip(1) {
        let GameEvent::DamageApplied { char_id, context, slices, .. } = event else { panic!("damage event expected") };
        assert_eq!(char_id, Some(3));
        assert_eq!(context.system_id, Some(7));
        assert_eq!(slices[0].qualification_epoch, 5);
        assert_eq!(slices[0].boundary_at, 10);
        assert_eq!(slices[0].first_occurred_at, 10);
        assert_eq!(slices[0].active_until, 10);
    }
    let id = LethalIdentity { settlement: damage.settlement, layer: Some(2) };
    assert_eq!(SourceKey::canonical("lethal", &id, 2).as_str(), SourceKey::canonical("lethal", &id, 2).as_str());
    assert_ne!(SourceKey::canonical("lethal", &id, 2).as_str(), SourceKey::canonical("lethal", LethalIdentity { settlement: damage.settlement, layer: Some(0) }, 0).as_str());
    let mut npc: Outbox = Outbox::default();
    pending().append(&mut npc);
    let (_, events) = crate::db::outbox::tests::split(npc);
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| matches!(event, GameEvent::DamageApplied { char_id: None, .. })));
}
