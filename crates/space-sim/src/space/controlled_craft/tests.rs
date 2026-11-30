//! Token, control-loss and stale-release essentials for the shared fence.
use crate::space::system::tests::ball;
use crate::space::System;
use std::sync::Arc;

fn system() -> System {
    let mut system = System::new(1, Arc::default(), 1000);
    let mut craft = ball(30, None, 0.0);
    craft.owner_id = 20;
    let pos = craft.pos;
    system.insert(craft);
    // Same persistent membership register_drone records for a space child.
    system.snapshot_generation = system.snapshot_generation.checked_add(1).expect("snapshot generation exhausted");
    system.snapshot_positions.insert(30, (system.snapshot_generation, pos));
    system
}

#[test]
fn claim_survives_control_loss_and_rejects_a_stale_release() {
    let mut system = system();
    assert!(system.bind_control(30, Some(10), Some(20)));
    let first = system.control_snapshot(30).unwrap();
    assert!(system.claim_contact(30, 7));
    assert!(system.owns_contact(30, 7));
    assert!(!system.claim_contact(30, 8));

    assert!(system.lose_control(30));
    let lost = system.control_snapshot(30).unwrap();
    assert_eq!(lost.controller, None);
    assert_ne!(lost.control_epoch, first.control_epoch);
    assert_eq!(lost.owner, 20);
    assert!(system.owns_contact(30, 7));
    assert_eq!(lost.membership, first.membership);

    assert!(!system.release_contact(30, 6));
    assert!(system.owns_contact(30, 7));
    assert!(system.release_contact(30, 7));
    assert!(!system.owns_contact(30, 7));

    assert!(system.claim_contact(30, 9));
    assert!(!system.release_contact(30, 7));
    assert!(system.owns_contact(30, 9));
    assert!(system.remove_control(30).is_some());
    assert!(!system.owns_contact(30, 9));
    assert!(system.control_snapshot(30).is_none());
}

#[test]
fn rebind_does_not_replace_an_owned_contact() {
    let mut system = system();
    assert!(system.bind_control(30, Some(10), Some(20)));
    let first = system.control_snapshot(30).unwrap();
    assert!(system.claim_contact(30, 7));
    assert!(!system.bind_control(30, Some(11), Some(21)));
    let kept = system.control_snapshot(30).unwrap();
    assert_eq!(kept.control_epoch, first.control_epoch);
    assert_eq!(kept.controller, Some(10));
    assert!(system.owns_contact(30, 7));
    assert!(system.release_contact(30, 7));
    assert!(system.bind_control(30, Some(11), Some(21)));
    let rebound = system.control_snapshot(30).unwrap();
    assert_ne!(rebound.control_epoch, first.control_epoch);
    assert_eq!(rebound.controller, Some(11));
    assert!(!system.owns_contact(30, 7));
}

#[test]
fn combat_owner_requires_the_live_ball() {
    let mut system = system();
    system.insert(ball(10, Some(20), 0.0));
    assert!(system.bind_control(30, Some(10), Some(20)));
    assert_eq!(system.combat_owner(10), Some(20));
    assert_eq!(system.combat_owner(30), Some(20));
    system.balls.get_mut(&30).unwrap().owner_id = infinity_core::consts::OWNER_UNOWNED;
    assert_eq!(system.combat_owner(30), None);
    system.balls.get_mut(&30).unwrap().char_id = Some(21);
    assert_eq!(system.combat_owner(30), Some(21));
    system.balls.remove(&30);
    assert_eq!(system.combat_owner(30), None);
}
