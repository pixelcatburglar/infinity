//! Persistent system effects exercised by actual resident condition and fit replacement.
use super::{recover, testing::snapshot, System};
use crate::lua::content::sov_upgrades::{Effect, SystemTarget};
use crate::services::{fit::{Fit, attributes::tests::ship_fit}, combat::groups_health::{Condition, ShipStats}};
use crate::space::tests::destiny_reference::ship;
use infinity_core::consts::dogma::{ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, operations::OP_POST_PERCENT};
use infinity_dogma::Key;
use std::sync::Arc;

fn enter(system: &mut System, id: i64, fit: Fit) {
    let mut ball = ship(id, [0.0; 3], [0.0; 3]);
    ball.type_id = 1;
    ball.owner_id = id;
    ball.char_id = Some(id);
    system.add_persistent_ship(ball);
    let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
    system.install_condition(id, Condition { now: stats.max, stats, shield_at: infinity_core::time::filetime_now() }, fit);
}
fn defense() -> Effect {
    Effect::SystemModifier { attribute_id: Some(ATTR_SHIELD_CAPACITY), operation: OP_POST_PERCENT,
        value: 50.0, target: SystemTarget::Ship }
}
fn maximum(system: &System, id: i64) -> f64 { system.combat_health_scalars(id).unwrap().0[0] }

#[test]
fn existing_entering_refitted_and_departing_hulls_use_the_current_system_source() {
    crate::tests::init_config();
    let mut system = System::new(1, Arc::default(), 0);
    let base = ShipStats::from_fit(&ship_fit(&[]).dogma, Key::Ship).max[0];
    enter(&mut system, 10, ship_fit(&[]));
    recover(&mut system, snapshot(1, 50, 1, 1, vec![defense()]));
    assert_eq!(maximum(&system, 10), base * 1.5, "already present defense is rebased");
    enter(&mut system, 11, ship_fit(&[]));
    assert_eq!(maximum(&system, 11), base * 1.5, "new arrivals share the same source");
    let replacement = ship_fit(&[(ATTR_ARMOR_HP, 200.0)]);
    let before = ship_fit(&[]);
    let patch = replacement.into_committed_fitting(&before);
    let generation = system.persistent_generation(10).unwrap();
    assert!(system.publish_fitting(10, 10, generation, patch, Vec::new()));
    assert_eq!(maximum(&system, 10), base * 1.5, "refit cannot discard a live system source");
    let moved = system.remove_ball(11).unwrap();
    let mut other = System::new(2, Arc::default(), 0);
    other.add_persistent_ship(moved);
    // Admission strips any source carried by a fit from a different system.
    let mut carried = ship_fit(&[]);
    carried.dogma.replace_system_modifiers(system.upgrade_modifiers());
    let stats = ShipStats::from_fit(&carried.dogma, Key::Ship);
    other.install_condition(11, Condition { now: stats.max, stats, shield_at: infinity_core::time::filetime_now() }, carried);
    assert_eq!(maximum(&other, 11), base);
}

#[test]
fn recovered_owner_source_survives_stale_withdrawal_and_empty_current_snapshot_removes_it() {
    crate::tests::init_config();
    let mut restarted = System::new(1, Arc::default(), 0);
    recover(&mut restarted, snapshot(1, 51, 2, 4, vec![defense()]));
    enter(&mut restarted, 12, ship_fit(&[]));
    let boosted = maximum(&restarted, 12);
    let mut stale = snapshot(1, 50, 1, 99, Vec::new());
    stale.online.clear();
    recover(&mut restarted, stale);
    assert_eq!(maximum(&restarted, 12), boosted);
    let mut current = snapshot(1, 51, 2, 5, Vec::new());
    current.online.clear();
    recover(&mut restarted, current);
    assert_eq!(maximum(&restarted, 12), boosted / 1.5);
}
