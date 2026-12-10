//! System operands use the production evaluator and real overload selection.
use super::{empty, fixture_node, space_type};
use crate::{Key, Location, system::{SystemModifier, SystemTarget}};
use infinity_core::consts::dogma::{ATTR_ARMOR_HP, operations::OP_POST_PERCENT};
use std::sync::Arc;

#[test]
fn system_ship_operands_replace_and_withdraw_without_touching_modules() {
    let mut fit = space_type(infinity_sde::testing::types::overload_fixture(empty()), 1);
    let mut module = fixture_node(Location::Ship);
    module.overrides = vec![(ATTR_ARMOR_HP, 40.0)];
    fit.insert_node(Key::Module(2), module);
    let source = Arc::from([SystemModifier { attribute_id: Some(ATTR_ARMOR_HP), operation: OP_POST_PERCENT,
        value: 20.0, target: SystemTarget::Ship }]);
    fit.replace_system_modifiers(source);
    assert!((fit.value(Key::Ship, ATTR_ARMOR_HP) - 120.0).abs() < 1e-9);
    assert_eq!(fit.value(Key::Module(2), ATTR_ARMOR_HP), 40.0);
    fit.replace_system_modifiers(Arc::from([]));
    assert_eq!(fit.value(Key::Ship, ATTR_ARMOR_HP), 100.0);
}

#[test]
fn overheat_improves_the_running_benefit_not_the_final_attribute() {
    let mut fit = space_type(infinity_sde::testing::types::overload_fixture(empty()), 1);
    let mut module = fixture_node(Location::Ship);
    module.type_id = 2;
    module.data_position = fit.sde.types.position(2);
    fit.insert_node(Key::Module(2), module);
    fit.replace_system_modifiers(Arc::from([SystemModifier { attribute_id: None,
        operation: OP_POST_PERCENT, value: 10.0, target: SystemTarget::Overheat }]));
    assert_eq!(fit.value(Key::Ship, ATTR_ARMOR_HP), 100.0, "inactive overload grants nothing");
    fit.set_module_overloaded(2, true);
    assert!((fit.value(Key::Ship, ATTR_ARMOR_HP) - 155.0).abs() < 1e-9,
        "a +50 HP overload gains 10% of its benefit, not 10% of the 150 HP result");
    fit.replace_system_modifiers(Arc::from([]));
    assert_eq!(fit.value(Key::Ship, ATTR_ARMOR_HP), 150.0);
    fit.set_module_overloaded(2, false);
    assert_eq!(fit.value(Key::Ship, ATTR_ARMOR_HP), 100.0);
}

#[test]
fn absolute_warp_bonus_follows_existing_modifiers_and_live_nonunit_base() {
    use infinity_core::consts::dogma::{ATTR_BASE_WARP_SPEED, ATTR_WARP_SPEED_MULTIPLIER,
        operations::{OP_MOD_ADD, OP_POST_MUL}};
    let mut fit = space_type(infinity_sde::testing::types::overload_fixture(empty()), 1);
    fit.edit_node(&Key::Ship, |node| {
        node.overrides = vec![(ATTR_BASE_WARP_SPEED, 2.0), (ATTR_WARP_SPEED_MULTIPLIER, 4.0)];
        node.overrides.sort_unstable_by_key(|entry| entry.0);
    }).unwrap();
    let multiplier = SystemModifier { attribute_id: Some(ATTR_WARP_SPEED_MULTIPLIER),
        operation: OP_POST_MUL, value: 1.5, target: SystemTarget::Ship };
    fit.replace_system_modifiers(Arc::from([multiplier]));
    let speed = |fit: &crate::Evaluator| fit.value(Key::Ship, ATTR_BASE_WARP_SPEED)
        * fit.value(Key::Ship, ATTR_WARP_SPEED_MULTIPLIER);
    let original = speed(&fit);
    fit.replace_system_modifiers(Arc::from([multiplier, SystemModifier {
        attribute_id: Some(ATTR_WARP_SPEED_MULTIPLIER), operation: OP_MOD_ADD,
        value: 2.0, target: SystemTarget::WarpSpeed }]));
    assert!((speed(&fit) - original - 2.0).abs() < 1e-9);
    fit.edit_node(&Key::Ship, |node| {
        node.overrides.iter_mut().find(|entry| entry.0 == ATTR_BASE_WARP_SPEED).unwrap().1 = 3.0;
    }).unwrap();
    assert!((speed(&fit) - 20.0).abs() < 1e-9, "3 * (4 * 1.5) + 2, not a frozen-base or premultiplied bonus");
}
