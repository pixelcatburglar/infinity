//! Synthetic static data shared by database-free combat tests.
//! Fixtures use the production row constructor, never the private indexes.
use std::sync::Arc;
use crate::{Sde, types::Types, rows::types::{TypeRow, AttributeRow, EffectRow}};
use crate::rows::types::GroupRow;
use infinity_core::consts::{CATEGORY_SHIP, dogma::*};

const TEST_TYPE_ID: i32 = 1;
const TEST_HITPOINTS: f64 = 100.0;
const TEST_RECHARGE_MS: f64 = 1000.0;
const TEST_RESONANCE: f64 = 1.0;

fn row(type_id: i32, group_id: Option<i32>) -> TypeRow {
    TypeRow { type_id, group_id, category_id: None, ship_class: None, name: None, lower_name: None,
        mass: None, capacity: None, volume: None, radius: None, portion_size: None,
        base_price: None, meta_level: None, published: None, market_group_id: None, race_id: None, icon_id: None }
}

fn fixture(base: Sde, groups: &[(i32, Option<i32>)], attributes: &[(i32, Vec<(i32, f64)>)],
    fields: &[(i32, Option<f64>, Option<f64>)], effects: &[(i32, Vec<i32>)]) -> Sde {
    let mut hull = row(TEST_TYPE_ID, None);
    hull.category_id = Some(CATEGORY_SHIP);
    let mut rows = vec![hull];
    rows.extend(groups.iter().map(|&(id, group)| row(id, group)));
    for &(id, capacity, volume) in fields {
        let item = rows.iter_mut().rev().find(|item| item.type_id == id).unwrap();
        item.capacity = capacity;
        item.volume = volume;
    }
    let mut values = vec![
        (ATTR_STRUCTURE_HP, TEST_HITPOINTS), (ATTR_ARMOR_HP, TEST_HITPOINTS),
        (ATTR_SHIELD_CAPACITY, TEST_HITPOINTS), (ATTR_CAPACITOR_CAPACITY, TEST_HITPOINTS),
        (ATTR_RECHARGE_RATE, TEST_RECHARGE_MS), (ATTR_SHIELD_RECHARGE_RATE, TEST_RECHARGE_MS),
        (ATTR_SHIELD_EM_DAMAGE_RESONANCE, TEST_RESONANCE), (ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE, TEST_RESONANCE),
        (ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, TEST_RESONANCE), (ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE, TEST_RESONANCE),
        (ATTR_ARMOR_EM_DAMAGE_RESONANCE, TEST_RESONANCE), (ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE, TEST_RESONANCE),
        (ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, TEST_RESONANCE), (ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE, TEST_RESONANCE),
        (ATTR_STRUCTURE_EM_DAMAGE_RESONANCE, TEST_RESONANCE), (ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE, TEST_RESONANCE),
        (ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE, TEST_RESONANCE), (ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE, TEST_RESONANCE),
    ];
    values.sort_unstable_by_key(|value| value.0);
    let mut attrs: Vec<_> = values.into_iter().map(|(attribute_id, value)| AttributeRow { type_id: TEST_TYPE_ID, attribute_id, value }).collect();
    for (id, values) in attributes {
        attrs.retain(|row| row.type_id != *id);
        let mut values = values.clone();
        values.sort_unstable_by_key(|value| value.0);
        attrs.extend(values.into_iter().map(|(attribute_id, value)| AttributeRow { type_id: *id, attribute_id, value }));
    }
    let effects = effects.iter().flat_map(|(id, effects)| effects.iter().map(move |&effect_id| EffectRow { type_id: *id, effect_id, is_default: false })).collect();
    let types = Types::from_rows(rows, vec![], vec![], attrs, effects, vec![]);
    Sde { types, ..base }
}

pub fn combat_fixture(base: Sde) -> Arc<Sde> {
    Arc::new(fixture(base, &[], &[], &[], &[]))
}

pub fn placement_fixture(base: Sde, groups: &[(i32, Option<i32>)]) -> Arc<Sde> {
    Arc::new(fixture(base, groups, &[], &[], &[]))
}

pub fn attribute_fixture(base: Sde, groups: &[(i32, Option<i32>)], attributes: &[(i32, Vec<(i32, f64)>)]) -> Arc<Sde> {
    Arc::new(fixture(base, groups, attributes, &[], &[]))
}

/// Register the groups of an otherwise empty synthetic dataset.
pub fn add_groups(sde: &mut Sde, groups: &[i32]) {
    sde.types = Types::from_rows(vec![], groups.iter().map(|&group_id| GroupRow {
        group_id, category_id: None, name: None, lower_name: None,
    }).collect(), vec![], vec![], vec![], vec![]);
}

pub fn capacity_fixture(base: Sde, groups: &[(i32, Option<i32>)], fields: &[(i32, Option<f64>, Option<f64>)], attributes: &[(i32, Vec<(i32, f64)>)]) -> Arc<Sde> {
    Arc::new(fixture(base, groups, attributes, fields, &[]))
}

pub fn overload_fixture(base: Sde) -> Arc<Sde> {
    use super::dogma::{overload_fixture, BONUS_ATTRIBUTE, OVERLOAD_EFFECT};
    let mut sde = fixture(base, &[(2, None)], &[(2, vec![(BONUS_ATTRIBUTE, 50.0)])], &[], &[(2, vec![OVERLOAD_EFFECT])]);
    sde.dogma = overload_fixture();
    sde.types.index_modifiers(&sde.dogma);
    Arc::new(sde)
}

pub fn effect_fixture(base: Sde, groups: &[(i32, Option<i32>)], attributes: &[(i32, Vec<(i32, f64)>)], effects: &[(i32, Vec<i32>)]) -> Arc<Sde> {
    Arc::new(fixture(base, groups, attributes, &[], effects))
}
