use super::*;
use tokio::sync::oneshot::error::TryRecvError;

#[test]
fn missing_sources_never_pass_either_guard() {
    let system = System::new(1, Arc::new(crate::space::Pilots::default()), 0);
    assert!(!SourceGuard::Npc { source: 1, target: 2, generation: 3 }.valid(&system));
    assert!(!SourceGuard::Drone { source: 1, target: 2, generation: 3 }.valid(&system));
}

fn offense() -> crate::space::combat::law::AcceptedOffense {
    let activation = [7; 16];
    let generation = u64::from_be_bytes(activation[8..].try_into().expect("fixed activation"));
    let event = crate::lua::events::GameEvent::CrimeAccepted {
        char_id: 1, context: infinity_service::facts::FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: Some(1), station_id: None, origin: infinity_service::facts::FactOrigin::Natural },
        source: crate::lua::events::combat::CombatEntity { item_id: 1, type_id: 1, incarnation: activation, character_id: Some(1), corporation_id: None, alliance_id: None, faction_id: None },
        target: crate::lua::events::combat::CombatEntity { item_id: 2, type_id: 1, incarnation: [2; 16], character_id: Some(2), corporation_id: None, alliance_id: None, faction_id: None },
        module_id: Some(10), weapon_type_id: Some(20), effect_id: Some(30),
        settlement: crate::lua::events::combat::SettlementId { source_instance: activation, generation, sequence: 1, target_id: 2, target_incarnation: [2; 16] },
        aggressor: 1, target_owner: crate::lua::events::combat::AcceptedOwner::Character { character: 2, expiry: Some(20) }, occurred_at: 10, system_id: 1, region_id: None, penalty: 0.1, right_expiry: Some(20),
    };
    crate::space::combat::law::AcceptedOffense { key: "original".into(), event }
}

fn attempt(stored: Option<crate::space::combat::law::AcceptedOffense>) -> (PreparedCombatAttempt, tokio::sync::oneshot::Receiver<Option<crate::space::combat::law::AcceptedOffense>>) {
    let mut attempt = PreparedCombatAttempt::new(crate::space::combat_facts::CombatSource {
        actual_actor_character: Some(1), entity: crate::lua::events::combat::CombatEntity { item_id: 1, type_id: 1, incarnation: [7; 16], character_id: Some(1), corporation_id: None, alliance_id: None, faction_id: None },
        context: infinity_service::facts::FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: Some(1), station_id: None, origin: infinity_service::facts::FactOrigin::Natural },
        source_is_npc: false, npc_security_multiplier: None, controller_incarnation: None, controller_assembly_id: None, module_id: Some(10), effect_id: Some(30), weapon_type_id: Some(20), activation: [7; 16], sequence: 1,
    }, std::sync::Weak::new(), 1);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    attempt.acceptance = Some(sender);
    if let Some(stored) = stored { attempt.hold_reserved(stored); }
    (attempt, receiver)
}

#[test]
fn detached_acceptance_keeps_original_payload_and_cancels_once() {
    let original = offense();
    let original_key = original.key.clone();
    let mut expected = original.event.clone();
    let crate::lua::events::GameEvent::CrimeAccepted { module_id, weapon_type_id, .. } = &mut expected else { panic!("crime fixture") };
    *module_id = Some(11);
    *weapon_type_id = Some(21);
    let (mut owned, mut owned_rx) = attempt(Some(original));
    owned.reattribute(11, 21);
    let detached = super::super::weapons::detach_reserved(&mut owned, Some(original_key.as_str())).expect("the original key detaches the stored offense");
    assert!(owned.acceptance.is_none() && owned.reserved_offense.is_none());
    drop(owned);
    detached.accept_owned();
    let accepted = owned_rx.try_recv().expect("the detached handle sends one result").expect("acceptance carries the original offense");
    assert_eq!(accepted.key, original_key);
    assert_eq!(accepted.event, expected);
    assert!(matches!(owned_rx.try_recv(), Err(TryRecvError::Closed)));

    let (mut wrong, mut wrong_rx) = attempt(Some(offense()));
    assert!(super::super::weapons::detach_reserved(&mut wrong, Some("other")).is_none());
    assert!(wrong.acceptance.is_none() && wrong.reserved_offense.is_none());
    assert!(matches!(wrong_rx.try_recv(), Ok(None)));
    drop(wrong);
    assert!(matches!(wrong_rx.try_recv(), Err(TryRecvError::Closed)));

    let (mut missing, mut missing_rx) = attempt(None);
    assert!(super::super::weapons::detach_reserved(&mut missing, Some("original")).is_none());
    assert!(missing.acceptance.is_none() && missing.reserved_offense.is_none());
    assert!(matches!(missing_rx.try_recv(), Ok(None)));
    drop(missing);
    assert!(matches!(missing_rx.try_recv(), Err(TryRecvError::Closed)));

    let (mut abandoned, mut abandoned_rx) = attempt(Some(offense()));
    let abandoned_handle = super::super::weapons::detach_reserved(&mut abandoned, Some("original")).expect("the valid handle detaches");
    drop(abandoned);
    drop(abandoned_handle);
    assert!(matches!(abandoned_rx.try_recv(), Ok(None)));
    assert!(matches!(abandoned_rx.try_recv(), Err(TryRecvError::Closed)));

    let (mut cancelled, mut cancelled_rx) = attempt(Some(offense()));
    let cancelled_handle = super::super::weapons::detach_reserved(&mut cancelled, Some("original")).expect("the valid handle detaches");
    drop(cancelled);
    cancelled_handle.cancel_owned();
    assert!(matches!(cancelled_rx.try_recv(), Ok(None)));
    assert!(matches!(cancelled_rx.try_recv(), Err(TryRecvError::Closed)));

    let original = offense();
    let original_key = original.key.clone();
    let expected = original.event.clone();
    let (mut ordinary, mut ordinary_rx) = attempt(Some(original));
    super::super::weapons::accept_reserved(&mut ordinary, original_key.as_str());
    assert!(ordinary.acceptance.is_none() && ordinary.reserved_offense.is_none());
    let accepted = ordinary_rx.try_recv().expect("the ordinary path sends one result").expect("acceptance carries the original offense");
    assert_eq!(accepted.key, original_key);
    assert_eq!(accepted.event, expected);
    assert!(matches!(ordinary_rx.try_recv(), Err(TryRecvError::Closed)));
}
