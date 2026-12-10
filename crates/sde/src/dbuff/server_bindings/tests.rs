//! Startup binding coverage: one compiler and effective get.
use super::*;
use infinity_core::consts::dogma::operations::OP_POST_PERCENT;
use infinity_core::consts::dogma::{ATTR_DAMAGE_MULTIPLIER, ATTR_MAX_VELOCITY, ATTR_MISSILE_DAMAGE_MULTIPLIER};

fn native(id: i64, attribute: i64) -> crate::rows::dbuff::Row {
    crate::rows::dbuff::Row {
        key: Some(id.to_string()),
        data: format!(r#"{{"_key":{id},"aggregateMode":"Maximum","operationName":"PostAssignment","itemModifiers":[{{"dogmaAttributeID":{attribute}}}]}}"#),
    }
}

#[test]
fn shared_compiler_keeps_native_rows_until_a_replacement_is_installed() {
    let dbuffs = Dbuffs::from_rows(vec![native(3, 3171), native(58, 3326), native(27, 37)], &[]).unwrap();
    assert_eq!(dbuffs.collections.get(&3).unwrap().native.modifiers[0].modifier.modified, 3171);
    assert_eq!(dbuffs.get(3).unwrap().modifiers[0].modifier.modified, 3171, "no authored binding yet");
    assert_eq!(dbuffs.get(27).unwrap().aggregate, crate::dbuff::DbuffAggregate::Maximum);
    assert!(dbuffs.binding_identity().is_none());
}

#[test]
fn approved_percent_bindings_compile_and_preserve_percent_units() {
    let velocity = super::super::compile_collection("3", super::super::RawCollection {
        key: 3, aggregate_mode: "Minimum".into(), operation_name: "PostPercent".into(),
        item_modifiers: vec![super::super::RawAttribute { attribute: i64::from(ATTR_MAX_VELOCITY) }],
        location_modifiers: Vec::new(), location_group_modifiers: Vec::new(), location_required_skill_modifiers: Vec::new(),
    }).unwrap();
    let drones = super::super::compile_collection("58", super::super::RawCollection {
        key: 58, aggregate_mode: "Minimum".into(), operation_name: "PostPercent".into(),
        item_modifiers: Vec::new(), location_modifiers: Vec::new(),
        location_group_modifiers: vec![
            super::super::RawGroupAttribute { group: 100, attribute: i64::from(ATTR_DAMAGE_MULTIPLIER) },
            super::super::RawGroupAttribute { group: 100, attribute: i64::from(ATTR_MISSILE_DAMAGE_MULTIPLIER) },
        ],
        location_required_skill_modifiers: Vec::new(),
    }).unwrap();
    assert_eq!(velocity.1.modifiers[0].modifier.op, OP_POST_PERCENT);
    assert_eq!(velocity.1.modifiers[0].modifier.modified, ATTR_MAX_VELOCITY);
    assert_eq!(drones.1.modifiers.len(), 2);
    assert!(drones.1.modifiers.iter().all(|row| row.modifier.op == OP_POST_PERCENT && row.modifier.group == Some(100)));

}



#[test]
fn missing_attribute_reference_refuses_before_install() {
    let authored = AuthoredCollection {
        key: 3, aggregate_mode: "Minimum".into(), operation_name: "PostPercent".into(),
        item_modifiers: vec![super::super::RawAttribute { attribute: 37 }],
        location_category_modifiers: Vec::new(),
    };
    let types = crate::types::Types::from_rows(vec![], vec![], vec![], vec![], vec![], vec![]);
    assert!(expand(&authored, &types, &crate::dogma::Dogma::from_rows(vec![], vec![], vec![])).is_err());
}

#[test]
fn binding_preserves_every_native_row_and_unreplaced_collection() {
    use crate::rows::{types::{TypeRow, GroupRow}, dogma::AttributeRow};
    // Invented one-group inventory; operand IDs are the same named dogma
    // attributes the production binding validates.
    const AUTHORED: &[u8] = br#"{"schema":"industrial-invulnerability-bindings-v1","revision":"panic-postpercent-100","collections":[{"_key":3,"aggregateMode":"Minimum","operationName":"PostPercent","itemModifiers":[{"dogmaAttributeID":37}]},{"_key":58,"aggregateMode":"Minimum","operationName":"PostPercent","locationCategoryModifiers":[{"categoryID":18,"dogmaAttributeID":64},{"categoryID":18,"dogmaAttributeID":212}]}]}"#;
    let types = crate::types::Types::from_rows(vec![TypeRow {
        type_id: 1, group_id: Some(100), category_id: Some(CATEGORY_DRONE), ship_class: None, name: None, lower_name: None,
        mass: None, capacity: None, volume: None, radius: None, portion_size: None, base_price: None, meta_level: None,
        published: None, market_group_id: None, race_id: None, icon_id: None,
    }], vec![GroupRow { group_id: 100, category_id: Some(CATEGORY_DRONE), name: None, lower_name: None }],
        vec![], vec![], vec![], vec![]);
    let dogma = crate::dogma::Dogma::from_rows(
        [ATTR_MAX_VELOCITY, ATTR_DAMAGE_MULTIPLIER, ATTR_MISSILE_DAMAGE_MULTIPLIER].into_iter().map(|attribute_id| AttributeRow {
            attribute_id, name: None, default_value: None, stackable: None, high_is_good: None,
        }).collect(), vec![], vec![]);
    let rows = || vec![native(3, 3171), native(58, 3326), native(27, 37)];
    let original = Dbuffs::from_rows(rows(), AUTHORED).unwrap();
    let mut bound = Dbuffs::from_rows(rows(), AUTHORED).unwrap();
    bound.bind_server_policy(&types, &dogma).unwrap();
    for id in [3, 58, 27] {
        let loaded = &original.collections[&id].native;
        let retained = &bound.collections[&id].native;
        assert_eq!(loaded.aggregate, retained.aggregate);
        fn shape(row: &super::super::DbuffModifier) -> (&str, &str, i32, i32, i32, Option<i32>, Option<i32>, Option<i32>) {
            let m = &row.modifier;
            (m.func.as_str(), m.domain.as_str(), m.op, m.modified, m.modifying, m.group, m.skill, m.target_category)
        }
        assert!(loaded.modifiers.iter().map(shape).eq(retained.modifiers.iter().map(shape)));
    }
    assert_eq!(bound.get(3).unwrap().modifiers[0].modifier.modified, ATTR_MAX_VELOCITY);
    assert_eq!(bound.get(58).unwrap().modifiers.len(), 2);
    assert_eq!(bound.get(27).unwrap().aggregate, crate::dbuff::DbuffAggregate::Maximum);
    assert_eq!(bound.authored_binding_bytes(), AUTHORED);
}
