//! Explicit no-slot context for HP-only synthetic squadron tests.
//! A production launch never uses this helper: a missing retained slot is
//! incomplete provenance, not an empty resource fallback.

use crate::space::combat::squadron::{Entry, Member, Squadron};
use crate::space::fighters::resources::MemberSlots;

/// One HP-only member with every type slot absent.
pub(crate) fn member(ordinal: u8, incarnation: i64, roster_generation: i64, checkpoint_revision: i64, shield: f64, capacity: f64, resonance: [f64; 4]) -> Member {
    Member { ordinal, roster_generation, incarnation, checkpoint_revision, shield, capacity, resonance, slots: [None; 3] }
}

/// A squadron whose retained type defines no slots. Callers that need a slot
/// supply the real retained specification instead.
pub(crate) fn squadron(members: Vec<Member>) -> Option<Squadron> {
    let roster_generation = members.first().map(|member| member.roster_generation)?;
    Some(Squadron::new(Entry {
        control_epoch: 0, squadron_revision: 0, roster_generation, fences: [None; 3], slots: Vec::new(), source: crate::space::combat::squadron::EntrySource::Synthetic,
    }, members)?)
}

/// The empty slot array shared by every synthetic member.
pub(crate) fn empty_slots() -> MemberSlots { [None; 3] }
/// One stopped squadron ball for damage-encoder tests.
pub(crate) fn ball(id: i64, pilot: Option<i64>) -> crate::space::Ball {
    crate::space::Ball {
        id, type_id: 1, owner_id: 1, corp_id: 1, alliance_id: -1, char_id: pilot,
        signature_radius: None, mode: crate::space::MODE_STOP, radius: 1.0, mass: 1.0,
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3],
        goto: [0.0; 3], follow_id: 0, old_pos: [0.0; 3], old_vel: [0.0; 3],
        segment_acceleration: None, follow_range: 0.0, free: true, global: false, massive: true,
        interactive: pilot.is_some(), warp: crate::space::WarpState::default(), last_ms: 0,
        interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim: Vec::new(),
    }
}

/// The production damage encoder for one detached squadron.
pub(crate) fn encoded(squadron: &Squadron) -> marshal::Value {
    use crate::services::fit::Fit;
    use infinity_dogma::Key;
    use crate::space::combat::{ActorCombatRecord, CombatPhase, Health};
    let mut system = crate::space::System::default();
    system.insert(ball(1, None));
    system.actor_combat.insert(1, ActorCombatRecord {
        _ship_pin: None,
        health: Health::Squadron(squadron.clone()),
        fit: Fit::for_space_type(std::sync::Arc::new(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new()),
        fit_key: Key::Ship, fit_revision: 0, membership_generation: 1, body_source_generation: None, source_sequence: 0, assembly: None,
        revision: 1, saved_revision: 1, character_timer: None, contributions: std::collections::HashMap::new(),
        phase: CombatPhase::Live, pending: None, member_loss: None, member_loss_queue: Vec::new(), stack: squadron.live() as i64,
        loaded: std::collections::HashMap::new(), spool_readouts: Vec::new(), reactive_armor: None, law: crate::space::combat::law::LawSlot::unavailable(),
        modules: Default::default(),
    });
    system.damage_state(1).unwrap()
}
#[cfg(any(feature = "tests-combat", feature = "tests-space"))]
pub(crate) fn prepared(squadron: Squadron, fit: crate::services::fit::Fit, key: infinity_dogma::Key) -> Option<super::PreparedSquadron> {
    super::FittedSquadron::new(fit, key).ok().map(|fitted| fitted.prepare(squadron))
}
#[cfg(feature = "tests-space")]
#[test]
fn dormant_receipt_keeps_progress_and_refuses_control_loss() {
    let mut system = crate::space::System::new(1, std::sync::Arc::default(), 0);
    let mut members = vec![member(0, 11, 1, 0, 1.0, 1.0, [0.0; 4])];
    members[0].slots[0] = Some(crate::space::fighters::resources::MemberSlot { remaining: Some(4), cooldown: None });
    let slot_spec = crate::lua::content::fighters::Slot { slot: 0, ability_id: 1, effect_id: 1, target_mode: "untargeted".into(), charges: Some(4), rearm_seconds: None, cooldown_seconds: Some(8.0), disallow_high_sec: false, disallow_low_sec: false, allow_in_force_field: None, turret_graphic_id: None, required_skill_ids: vec![], operand_attribute_ids: vec![] };
    let mut identity_members = [None; crate::space::fighters::resources::MAX_MEMBERS];
    identity_members[0] = Some(crate::space::combat::squadron::MemberIdentity { roster_generation: 1, ordinal: 0, incarnation: 11 });
    let identity = std::sync::Arc::new(crate::space::combat::squadron::InstallIdentity { item: 8, type_id: 1, owner: 1, system: 1, singleton: true, original_quantity: 1, content_namespace: "fighters".into(), content_version: "1".into(), controller_ship: None, controller_character: None, tube_flag: None, control_epoch: 0, roster_generation: 1, members: identity_members });
    let built = Squadron::new(Entry { control_epoch: 0, squadron_revision: 0, roster_generation: 1, fences: [Some((11, 0)), None, None], slots: vec![slot_spec], source: crate::space::combat::squadron::EntrySource::Persisted(identity.clone()) }, members).unwrap();
    let fresh_fit = |id: i64| {
        let mut fit = crate::services::fit::Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new());
        fit.dogma.include_drone(id, 1, Vec::new());
        fit
    };
    let fit = fresh_fit(8);
    let occupied_members = built.members().to_vec();
    let occupied_fit = fresh_fit(8);
    let core = prepared(built, fit, infinity_dogma::Key::Drone(8)).unwrap();
    let ball = crate::space::Ball { id: 8, type_id: 1, owner_id: 1, corp_id: 1, alliance_id: -1, char_id: None, signature_radius: None, mode: crate::space::MODE_STOP, radius: 1.0, mass: 1.0, max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3], goto: [0.0; 3], follow_id: 0, old_pos: [0.0; 3], old_vel: [0.0; 3], segment_acceleration: None, follow_range: 0.0, free: true, global: false, massive: true, interactive: false, warp: crate::space::WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new() };
    // Fixture corporation 1 is NPC: no player-corporation friendly-fire flag.
    let mut slot = super::InstallSlot::new(crate::services::fighters::prepare::Prepared { ball, core, identity, control: super::ControlIntent::Dormant, system: 1, law: Some(crate::space::combat::law::LawInputs { owner: crate::space::combat::law::OwnerKind::Character { character: 1, corporation: 1, alliance: None, friendly_fire: Default::default(), security: crate::space::combat::law::SecurityFact::new(1) }, wars: Vec::new() }) });
    let before_pending = slot.pending.as_ref().unwrap().ball.pos;
    let occupied = prepared(squadron(occupied_members).unwrap(), occupied_fit, infinity_dogma::Key::Drone(8)).unwrap();
    let admission = system.admit_squadron(8, super::SquadronPlacement::FreshPersistent).unwrap();
    let receipt = system.install_squadron(admission, occupied);
    assert!(system.ball(8).is_none() && system.persistent_generation(8).is_none() && system.control_snapshot(8).is_none());
    assert!(system.installed_squadron(8).is_some() && receipt.item == 8);
    assert!(matches!(super::install(&mut system, &mut slot), Err(super::InstallRefusal::WrongSystem)));
    assert!(slot.pending.is_some() && slot.pending.as_ref().unwrap().ball.pos == before_pending);
    assert!(system.ball(8).is_none() && system.control_snapshot(8).is_none() && system.installed_squadron(8).is_some());
    system.remove_ball(8);
    assert!(system.ball(8).is_none() && system.installed_squadron(8).is_none() && system.control_snapshot(8).is_none() && slot.pending.is_some());
    system.snapshot_positions.insert(8, (receipt.membership, [0.0; 3]));
    assert_eq!(system.persistent_generation(8), Some(receipt.membership));
    assert!(matches!(super::install(&mut system, &mut slot), Err(super::InstallRefusal::WrongSystem)));
    assert!(slot.pending.is_some() && system.ball(8).is_none() && system.control_snapshot(8).is_none() && system.installed_squadron(8).is_none());
    assert_eq!(system.persistent_generation(8), Some(receipt.membership));
    system.snapshot_positions.remove(&8);
    assert!(system.persistent_generation(8).is_none() && slot.pending.is_some());
    system.npc_wreck_install_ids(vec![8]);
    let wreck = system.npc_wreck_spawn(1, 1, 1, [1.0, 0.0, 0.0], 1.0, None, Vec::new()).unwrap();
    assert_eq!(wreck, 8);
    let crate::space::system::npc_wrecks::NpcWreckLookup::Ready(view) = system.npc_wreck_recovery_view(&crate::space::system::npc_wrecks::NpcWreckAccess::GmCleanup { character: 1 }, wreck) else { panic!("wreck view missing"); };
    let crate::space::system::npc_wrecks::NpcWreckLookup::Ready(guard) = system.claim_npc_wreck(&view.identity, crate::space::system::npc_wrecks::NpcWreckAccess::GmCleanup { character: 1 }, crate::space::system::npc_wrecks::NpcWreckOperation::Delete { items: vec![wreck], persistent_roots: Vec::new(), persistent: Vec::new() }) else { panic!("wreck claim missing"); };
    assert!(system.npc_wreck_blocks_insert(8));
    assert!(system.remove_ball(8).is_some());
    assert!(system.ball(8).is_none() && system.npc_wreck_blocks_insert(8));
    assert!(matches!(super::install(&mut system, &mut slot), Err(super::InstallRefusal::WrongSystem)));
    assert!(slot.pending.is_some() && system.ball(8).is_none() && system.control_snapshot(8).is_none() && system.installed_squadron(8).is_none());
    assert!(system.finish_npc_wreck(guard.claim(), crate::space::system::npc_wrecks::NpcWreckDisposition::RolledBack));
    drop(guard);
    assert!(!system.npc_wreck_blocks_insert(8) && system.ball(8).is_none() && slot.pending.is_some());
    slot.pending.as_mut().unwrap().ball.char_id = Some(1);
    assert!(matches!(super::install(&mut system, &mut slot), Err(super::InstallRefusal::WrongSystem)));
    assert!(slot.pending.is_some() && system.ball(8).is_none() && system.control_snapshot(8).is_none() && system.installed_squadron(8).is_none());
    slot.pending.as_mut().unwrap().ball.char_id = None;
    assert!(super::install(&mut system, &mut slot).is_ok() && slot.installed());
    system.set_ball_position(8, [4.0, 0.0, 0.0], |_, _| true);
    system.apply_scene_prefix(crate::space::collision::enabled());
    {
        let member = &mut system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().members_mut()[0];
        member.shield = 0.5;
        member.checkpoint_revision = 4;
        member.slots[0] = Some(crate::space::fighters::resources::MemberSlot { remaining: Some(1), cooldown: Some(crate::space::fighters::resources::Cooldown { started_at: 4, ends_at: 12 }) });
    }
    let progress = {
        let member = &system.actor_combat[&8].health.squadron().unwrap().members()[0];
        (system.ball(8).unwrap().pos, member.clone())
    };
    assert!(super::install(&mut system, &mut slot).is_ok());
    assert_eq!((system.ball(8).unwrap().pos, system.actor_combat[&8].health.squadron().unwrap().members()[0].clone()), progress);
    let installed = system.actor_combat[&8].health.squadron().unwrap().members()[0].clone();
    let saved_identity = system.actor_combat[&8].health.squadron().unwrap().identity().unwrap();
    {
        let member = &mut system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().members_mut()[0];
        member.incarnation = 12;
    }
    assert!(matches!(super::install(&mut system, &mut slot), Err(super::InstallRefusal::ReceiptMismatch)));
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0].incarnation, 12);
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0].shield, installed.shield);
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0].checkpoint_revision, installed.checkpoint_revision);
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0].slots, installed.slots);
    assert_eq!(system.ball(8).unwrap().pos, [4.0, 0.0, 0.0]);
    system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().members_mut()[0] = installed.clone();
    let replacement_identity = std::sync::Arc::new(crate::space::combat::squadron::InstallIdentity { item: saved_identity.item, type_id: saved_identity.type_id, owner: saved_identity.owner, system: saved_identity.system, singleton: saved_identity.singleton, original_quantity: saved_identity.original_quantity, content_namespace: saved_identity.content_namespace.clone(), content_version: "replaced".into(), controller_ship: saved_identity.controller_ship, controller_character: saved_identity.controller_character, tube_flag: saved_identity.tube_flag, control_epoch: saved_identity.control_epoch, roster_generation: saved_identity.roster_generation, members: saved_identity.members });
    system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().entry_mut().source = crate::space::combat::squadron::EntrySource::Persisted(replacement_identity);
    assert!(matches!(super::install(&mut system, &mut slot), Err(super::InstallRefusal::ReceiptMismatch)));
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().identity().unwrap().content_version, "replaced");
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0], installed);
    system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().entry_mut().source = crate::space::combat::squadron::EntrySource::Persisted(saved_identity);
    assert!(super::install(&mut system, &mut slot).is_ok());
    let saved_membership = system.persistent_generation(8).unwrap();
    let saved_position = system.snapshot_positions[&8];
    system.snapshot_positions.insert(8, (saved_membership.checked_add(1).unwrap(), saved_position.1));
    assert!(matches!(super::install(&mut system, &mut slot), Err(super::InstallRefusal::ReceiptMismatch)));
    assert_eq!(system.persistent_generation(8), Some(saved_membership.checked_add(1).unwrap()));
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0], installed);
    system.snapshot_positions.insert(8, saved_position);
    assert_eq!(system.persistent_generation(8), Some(saved_membership));
    assert!(super::install(&mut system, &mut slot).is_ok());
    let occupant = system.actor_combat[&8].health.squadron().unwrap().clone();
    let second_members = occupant.members().to_vec();
    let second_entry = occupant.entry().clone();
    let mut second = super::InstallSlot::new(crate::services::fighters::prepare::Prepared { ball: system.ball(8).unwrap().clone(), core: prepared(crate::space::combat::squadron::Squadron::new(second_entry, second_members).unwrap(), fresh_fit(8), infinity_dogma::Key::Drone(8)).unwrap(), identity: occupant.identity().unwrap(), control: super::ControlIntent::Dormant, system: 1, law: Some(crate::space::combat::law::LawInputs { owner: crate::space::combat::law::OwnerKind::Character { character: 1, corporation: 1, alliance: None, friendly_fire: Default::default(), security: crate::space::combat::law::SecurityFact::new(1) }, wars: Vec::new() }) });
    let before_members = system.actor_combat[&8].health.squadron().unwrap().members().to_vec();
    let before_ball = (system.ball(8).unwrap().id, system.ball(8).unwrap().type_id, system.ball(8).unwrap().owner_id, system.ball(8).unwrap().pos);
    assert!(matches!(super::install(&mut system, &mut second), Err(super::InstallRefusal::WrongSystem)));
    assert!(second.pending.is_some());
    assert_eq!((system.ball(8).unwrap().id, system.ball(8).unwrap().type_id, system.ball(8).unwrap().owner_id, system.ball(8).unwrap().pos), before_ball);
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members(), before_members.as_slice());
    assert!(system.remove_control(8).is_some());
    assert!(matches!(super::install(&mut system, &mut slot), Err(super::InstallRefusal::ReceiptMismatch)));
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0], installed);
    assert_eq!(system.ball(8).unwrap().pos, [4.0, 0.0, 0.0]);
}
