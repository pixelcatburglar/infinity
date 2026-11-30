use super::*;

fn row(key: i64, data: &str) -> dao::Row {
    dao::Row { key: Some(key.to_string()), data: data.to_string() }
}

const COLLECTION: &str = r#"{"_key": 7, "aggregateMode": "Minimum", "operationName": "ModAdd", "itemModifiers": [{"dogmaAttributeID": 9}], "locationModifiers": [{"dogmaAttributeID": 11}], "locationGroupModifiers": [{"groupID": 40, "dogmaAttributeID": 12}], "locationRequiredSkillModifiers": [{"skillID": 3300, "dogmaAttributeID": 13}]}"#;

fn modifiers(c: &DbuffCollection) -> Vec<(&str, i32, i32, Option<i32>, Option<i32>)> {
    c.modifiers.iter().map(|m| (m.modifier.func.as_str(), m.modifier.op, m.modifier.modified, m.modifier.group, m.modifier.skill)).collect()
}

#[test]
fn parses_all_four_selector_arrays() {
    let dbuffs = Dbuffs::from_rows(vec![row(7, COLLECTION)], &[]).unwrap();
    let c = dbuffs.get(7).unwrap();
    assert_eq!(c.aggregate, DbuffAggregate::Minimum);
    assert!(c.modifiers.iter().all(|m| m.modifier.domain == "itemID"));
    assert_eq!(modifiers(c), [
        ("ItemModifier", OP_MOD_ADD, 9, None, None),
        ("LocationModifier", OP_MOD_ADD, 11, None, None),
        ("LocationGroupModifier", OP_MOD_ADD, 12, Some(40), None),
        ("LocationRequiredSkillModifier", OP_MOD_ADD, 13, None, Some(3300)),
    ]);
}

#[test]
fn rejects_malformed_rows() {
    for data in ["not json",
        r#"{"_key": 8, "aggregateMode": "Median", "operationName": "ModAdd"}"#,
        r#"{"_key": 8, "aggregateMode": "Maximum", "operationName": "Nope"}"#,
        r#"{"_key": 8, "aggregateMode": "Maximum", "operationName": "ModAdd", "itemModifiers": [{"dogmaAttributeID": -1}]}"#,
        r#"{"_key": 8, "aggregateMode": "Maximum", "operationName": "ModAdd", "locationGroupModifiers": [{"dogmaAttributeID": 5}]}"#] {
        assert!(Dbuffs::from_rows(vec![row(8, data)], &[]).is_err(), "{data}");
    }
    assert!(Dbuffs::from_rows(vec![row(9, r#"{"_key": 8, "aggregateMode": "Maximum", "operationName": "ModAdd"}"#)], &[]).is_err());
    assert!(Dbuffs::from_rows(vec![row(7, COLLECTION), row(7, COLLECTION)], &[]).is_err());
}