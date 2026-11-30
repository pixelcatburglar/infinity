use super::*;

fn activation(generation: u64) -> [u8; 16] {
    let mut value = [0; 16];
    value[8..].copy_from_slice(&generation.to_be_bytes());
    value
}
fn source(activation: [u8; 16]) -> crate::space::combat_facts::CombatSource {
    crate::space::combat_facts::CombatSource {
        actual_actor_character: Some(1),
        entity: crate::lua::events::combat::CombatEntity { item_id: 1, type_id: 1, incarnation: activation, character_id: Some(1), corporation_id: None, alliance_id: None, faction_id: None },
        context: infinity_service::facts::FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: Some(1), station_id: None, origin: infinity_service::facts::FactOrigin::Natural },
        source_is_npc: false, npc_security_multiplier: None, controller_incarnation: None, controller_assembly_id: None,
        module_id: None, effect_id: None, weapon_type_id: None, activation, sequence: 1,
    }
}

#[test]
fn duplicates_and_false_finish_are_consumed() {
    let mut replay = Replay::new(2);
    let a = activation(1);
    assert_eq!(replay.register(a, 1, 0), Ok(()));
    assert_eq!(replay.reserve(a, 1, 0), Ok(()));
    assert_eq!(replay.reserve(a, 1, 0), Err(Refusal::Replay));
    replay.finish(a, 1, 0, false);
    replay.finish(a, 1, 0, true);
    assert_eq!(replay.reserve(a, 1, 0), Err(Refusal::Replay));
    assert_eq!(replay.reserve(a, 1, 1), Ok(()));
}

#[test]
fn out_of_order_completion_preserves_pending_prefix() {
    let mut replay = Replay::new(3);
    let a = activation(1);
    replay.register(a, 1, 1).unwrap();
    for sequence in 1..=3 { replay.reserve(a, 1, sequence).unwrap(); }
    replay.finish(a, 1, 3, true);
    assert_eq!(replay.claim(a, 1, 1), Ok(()));
    assert_eq!(replay.claim(a, 1, 3), Err(Refusal::Replay));
    replay.finish(a, 1, 1, true);
    assert_eq!(replay.claim(a, 1, 2), Ok(()));
    assert_eq!(replay.reserve(a, 1, 3), Err(Refusal::Replay));
    replay.finish(a, 1, 2, true);
    assert_eq!(replay.reserve(a, 1, 4), Ok(()));
}

#[test]
fn capacity_never_evicts_sources_or_pending_attempts() {
    let mut replay = Replay::new(2);
    let a = activation(1);
    let b = activation(2);
    let c = activation(3);
    replay.register(a, 1, 1).unwrap();
    replay.register(b, 2, 1).unwrap();
    assert_eq!(replay.register(c, 3, 1), Err(Refusal::Full));
    replay.reserve(a, 1, 1).unwrap();
    replay.reserve(a, 1, 2).unwrap();
    assert_eq!(replay.reserve(b, 2, 1), Err(Refusal::Full));
    replay.finish(a, 1, 2, true);
    assert_eq!(replay.reserve(b, 2, 1), Err(Refusal::Full));
    replay.finish(a, 1, 1, true);
    assert_eq!(replay.reserve(b, 2, 1), Ok(()));
    assert_eq!(replay.reserve(a, 1, 1), Err(Refusal::Replay));
}

#[test]
fn registration_and_retirement_preserve_live_fences() {
    let mut replay = Replay::new(2);
    let a = activation(7);
    assert_eq!(replay.register(a, 8, 1), Err(Refusal::Invalid));
    replay.register(a, 7, 1).unwrap();
    assert_eq!(replay.register(a, 7, 1), Ok(()));
    replay.reserve(a, 7, 1).unwrap();
    assert_eq!(replay.register(a, 7, 2), Err(Refusal::Invalid));
    assert_eq!(replay.retire(a, 8), Err(Refusal::Invalid));
    assert_eq!(replay.retire(a, 7), Ok(()));
    assert_eq!(replay.register(a, 7, 1), Err(Refusal::Invalid));
    assert_eq!(replay.reserve(a, 7, 2), Err(Refusal::Invalid));
    assert_eq!(replay.claim(a, 7, 1), Ok(()));
    replay.finish(a, 7, 1, true);
    assert_eq!(replay.reserve(a, 7, 2), Err(Refusal::Invalid));
    assert_eq!(replay.reserve(activation(9), 9, 1), Err(Refusal::Invalid));
}

#[test]
fn retired_sources_release_capacity() {
    let mut replay = Replay::new(1);
    for generation in 0..5000 {
        let a = activation(generation);
        replay.register(a, generation, 1).unwrap();
        replay.reserve(a, generation, 1).unwrap();
        replay.retire(a, generation).unwrap();
        assert_eq!(replay.register(activation(generation + 1), generation + 1, 1), Err(Refusal::Full));
        replay.finish(a, generation, 1, false);
    }
}

#[test]
fn large_sequences_and_claim_are_safe() {
    let mut replay = Replay::new(2);
    let a = activation(u64::MAX);
    replay.register(a, u64::MAX, u64::MAX - 1).unwrap();
    replay.reserve(a, u64::MAX, u64::MAX).unwrap();
    assert_eq!(replay.claim(a, u64::MAX, u64::MAX), Ok(()));
    assert_eq!(replay.claim(a, u64::MAX, u64::MAX), Err(Refusal::Replay));
    replay.finish(a, u64::MAX, u64::MAX, false);
    assert_eq!(replay.reserve(a, u64::MAX, u64::MAX), Err(Refusal::Replay));
    assert_eq!(replay.reserve(a, u64::MAX, 0), Err(Refusal::Replay));
}
#[test]
fn native_finish_keeps_a_node_that_owes_crime_work() {
    let mut replay = Replay::new(1);
    let a = activation(1);
    replay.register(a, 1, 1).unwrap();
    replay.reserve(a, 1, 1).unwrap();
    let event = crate::lua::events::GameEvent::CrimeAccepted {
        char_id: 1, context: infinity_service::facts::FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: Some(1), station_id: None, origin: infinity_service::facts::FactOrigin::Natural },
        source: crate::lua::events::combat::CombatEntity { item_id: 1, type_id: 1, incarnation: a, character_id: Some(1), corporation_id: None, alliance_id: None, faction_id: None },
        target: crate::lua::events::combat::CombatEntity { item_id: 2, type_id: 1, incarnation: [2; 16], character_id: Some(2), corporation_id: None, alliance_id: None, faction_id: None },
        module_id: None, weapon_type_id: None, effect_id: None,
        settlement: crate::lua::events::combat::SettlementId { source_instance: a, generation: 1, sequence: 1, target_id: 2, target_incarnation: [2; 16] },
        aggressor: 1, target_owner: crate::lua::events::combat::AcceptedOwner::Corporation { corporation: 3 }, occurred_at: 10, system_id: 1, region_id: None, penalty: 0.0, right_expiry: None,
    };
    let second = event.clone();
    assert!(replay.attach_crime(a, 1, 1, crate::services::crimewatch::law::CrimeAttempt::new(event, "crime:0".into(), source(a))));
    assert!(replay.attach_crime(a, 1, 1, crate::services::crimewatch::law::CrimeAttempt::new(second, "crime:1".into(), source(a))));
    replay.finish(a, 1, 1, true);
    assert!(replay.has_pending_attempts());
    replay.retire(a, 1).unwrap();
    replay.record_crime(a, 1, "crime:0", crate::services::crimewatch::law::CrimeDisposition::Committed);
    replay.record_crime(a, 1, "crime:1", crate::services::crimewatch::law::CrimeDisposition::Unknown);
    replay.finish_crime(a, 1, 1);
    assert!(replay.has_pending_attempts(), "unknown stays owed after native completion");
    replay.record_crime(a, 1, "crime:1", crate::services::crimewatch::law::CrimeDisposition::Aborted);
    replay.finish_crime(a, 1, 1);
    assert!(!replay.has_pending_attempts());
}
#[test]
fn six_native_risks_keep_one_receipt_and_do_not_repeat_unknown() {
    let mut replay = Replay::new(2);
    let activation = activation(7);
    let generation = u64::from_be_bytes(activation[8..].try_into().unwrap());
    replay.register(activation, generation, 1).unwrap();
    replay.reserve(activation, generation, 1).unwrap();
    let event = crate::lua::events::GameEvent::CrimeAccepted {
        char_id: 1, context: infinity_service::facts::FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: Some(1), station_id: None, origin: infinity_service::facts::FactOrigin::Natural },
        source: crate::lua::events::combat::CombatEntity { item_id: 1, type_id: 1, incarnation: activation, character_id: Some(1), corporation_id: None, alliance_id: None, faction_id: None },
        target: crate::lua::events::combat::CombatEntity { item_id: 2, type_id: 1, incarnation: [2; 16], character_id: Some(2), corporation_id: None, alliance_id: None, faction_id: None },
        module_id: None, weapon_type_id: None, effect_id: None,
        settlement: crate::lua::events::combat::SettlementId { source_instance: activation, generation, sequence: 1, target_id: 2, target_incarnation: [2; 16] },
        aggressor: 1, target_owner: crate::lua::events::combat::AcceptedOwner::Character { character: 2, expiry: Some(20) }, occurred_at: 10, system_id: 1, region_id: None, penalty: 0.1, right_expiry: Some(20),
    };
    assert!(replay.attach_crime(activation, generation, 1, crate::services::crimewatch::law::CrimeAttempt::new(event.clone(), "turret".into(), source(activation))));
    assert!(replay.attach_crime(activation, generation, 1, crate::services::crimewatch::law::CrimeAttempt::new(event.clone(), "bank-a".into(), source(activation))));
    assert!(replay.attach_crime(activation, generation, 1, crate::services::crimewatch::law::CrimeAttempt::new(event.clone(), "bank-b".into(), source(activation))));
    assert!(replay.attach_crime(activation, generation, 1, crate::services::crimewatch::law::CrimeAttempt::new(event.clone(), "collision".into(), source(activation))));
    assert!(replay.attach_crime(activation, generation, 1, crate::services::crimewatch::law::CrimeAttempt::new(event.clone(), "cancelled".into(), source(activation))));
    assert!(replay.attach_crime(activation, generation, 1, crate::services::crimewatch::law::CrimeAttempt::new(event, "area".into(), source(activation))));
    replay.finish(activation, generation, 1, false);
    assert!(replay.has_pending_attempts(), "a zero accepted hit still owes every attached receipt");
    replay.record_crime(activation, 1, "turret", crate::services::crimewatch::law::CrimeDisposition::Committed);
    replay.record_crime(activation, 1, "bank-a", crate::services::crimewatch::law::CrimeDisposition::Committed);
    replay.record_crime(activation, 1, "bank-b", crate::services::crimewatch::law::CrimeDisposition::Committed);
    replay.finish_crime(activation, generation, 1);
    assert!(replay.has_pending_attempts(), "unresolved collision, cancellation, and area stay owed");
    replay.record_crime(activation, 1, "collision", crate::services::crimewatch::law::CrimeDisposition::Unknown);
    replay.finish_crime(activation, generation, 1);
    assert!(replay.has_pending_attempts(), "unknown is not success and is not replayed");
    replay.record_crime(activation, 1, "collision", crate::services::crimewatch::law::CrimeDisposition::Committed);
    replay.record_crime(activation, 1, "cancelled", crate::services::crimewatch::law::CrimeDisposition::Aborted);
    replay.record_crime(activation, 1, "area", crate::services::crimewatch::law::CrimeDisposition::Aborted);
    replay.finish_crime(activation, generation, 1);
    assert!(!replay.has_pending_attempts());
    replay.retire(activation, generation).unwrap();
}

#[test]
fn replay_storage_type_layout() {
    use std::mem::size_of;
    println!("replay type bytes: Replay={} Source={} Node={} OptionNode={} State={}",
        size_of::<Replay>(), size_of::<Source>(), size_of::<Node>(),
        size_of::<Option<Node>>(), size_of::<State>());
}
