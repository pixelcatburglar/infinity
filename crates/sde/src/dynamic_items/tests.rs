//! Parser and reference-validation tests using invented dynamic item definitions.
use super::*;
use serde_json::{json, Value};

fn definition() -> Value {
    json!({"_key": 1, "attributeIDs": {
        "10": {"_key": 10, "min": 0.5, "max": 1.5, "highIsGood": 0, "canEnsureGood": 1},
        "11": {"min": 1, "max": 2, "highIsGood": 1},
        "12": {"min": 1, "max": 1}
    }, "inputOutputMapping": [
        {"applicableTypes": [2, 3], "resultingType": 4},
        {"applicableTypes": [5], "resultingType": 6}
    ], "inputItemTypes": [], "badMutatorSkillTypeID": 0, "goodMutatorSkillTypeID": 0,
        "inputItemMetaLevelSum": 0, "canEnsureGoodAttributeCount": 0, "renewQuantity": 1})
}

fn parse(value: &Value) -> Result<(i32, Mutation), Exclusion> {
    parse_row(Some("1"), &value.to_string(), |_| Some(true))
}

#[test]
fn parses_full_mapping_and_ranges() {
    let (id, mutation) = parse(&definition()).unwrap();
    assert_eq!(id, 1);
    assert_eq!(mutation.result_type(2), Some(4));
    assert_eq!(mutation.result_type(5), Some(6));
    assert_eq!(mutation.result_type(6), None);
    assert_eq!(mutation.attributes.keys().copied().collect::<Vec<_>>(), vec![10, 11, 12]);
    assert_eq!((mutation.attributes[&10].min, mutation.attributes[&10].max), (0.5, 1.5));
    assert!(!mutation.is_fusion());
    assert_eq!(mutation.renew_quantity, 1);
    assert!(mutation.attributes[&10].can_ensure_good);
    assert!(!mutation.attributes[&10].high_is_good);
}

#[test]
fn resolves_explicit_and_original_polarity() {
    let mut absent = definition();
    absent["attributeIDs"]["10"].as_object_mut().unwrap().remove("highIsGood");
    assert!(parse(&absent).unwrap().1.attributes[&10].high_is_good);
    let fallback = parse_row(Some("1"), &absent.to_string(), |_| Some(false)).unwrap().1;
    assert!(!fallback.attributes[&10].high_is_good);
    for value in [json!(false), json!(true), json!(0), json!(1)] {
        let mut v = definition();
        let expected = flag(&value).unwrap();
        v["attributeIDs"]["10"]["highIsGood"] = value;
        let mutation = parse(&v).unwrap().1;
        assert_eq!((mutation.attributes[&10].min, mutation.attributes[&10].max), (0.5, 1.5));
        assert_eq!(mutation.attributes[&10].high_is_good, expected);
    }
    for value in [json!(null), json!(-1), json!(2), json!(1.0), json!("true"), json!([]), json!({})] {
        let mut v = definition();
        v["attributeIDs"]["10"]["highIsGood"] = value;
        assert!(matches!(parse(&v), Err(Exclusion::Malformed)), "{v}");
    }
}

#[test]
fn rejects_malformed_ranges_and_mappings() {
    let mut cases = Vec::new();
    let mut v = definition(); v["attributeIDs"]["10"]["min"] = json!(0); cases.push(v);
    let mut v = definition(); v["attributeIDs"]["10"]["max"] = json!("2"); cases.push(v);
    let mut v = definition(); v["attributeIDs"]["10"]["highIsGood"] = json!(2); cases.push(v);
    let mut v = definition(); v["attributeIDs"] = json!({}); cases.push(v);
    let mut v = definition(); v["attributeIDs"]["010"] = json!({"min": 1, "max": 2}); cases.push(v);
    let mut v = definition(); v["inputOutputMapping"] = json!([]); cases.push(v);
    let mut v = definition(); v["inputOutputMapping"][0]["applicableTypes"] = json!([]); cases.push(v);
    let mut v = definition(); v["inputOutputMapping"][1]["applicableTypes"] = json!([2]); cases.push(v);
    let mut v = definition(); v["inputOutputMapping"][0]["resultingType"] = json!(0); cases.push(v);
    let mut v = definition(); v["inputOutputMapping"][0]["applicableTypes"] = json!(["2"]); cases.push(v);
    for value in cases { assert!(matches!(parse(&value), Err(Exclusion::Malformed)), "{value}"); }
    assert!(matches!(parse_row(Some("2"), &definition().to_string(), |_| Some(true)), Err(Exclusion::Malformed)));
    assert!(matches!(parse_row(Some("1"), "{\"_key\":1,\"attributeIDs\":{\"10\":{\"min\":1e999,\"max\":1}},\"inputOutputMapping\":[]}", |_| Some(true)), Err(Exclusion::Malformed)));
}

#[test]
fn loads_fusion_rules_and_rejects_unknown_references() {
    let mut fusion = definition();
    fusion["inputItemTypes"] = json!([7, 8]);
    fusion["badMutatorSkillTypeID"] = json!(9);
    fusion["goodMutatorSkillTypeID"] = json!(8);
    fusion["inputItemMetaLevelSum"] = json!(6);
    fusion["canEnsureGoodAttributeCount"] = json!(1);
    fusion["renewQuantity"] = json!(3);
    let mutation = parse(&fusion).unwrap().1;
    assert!(mutation.is_fusion());
    assert_eq!(mutation.input_item_types, vec![7, 8]);
    assert_eq!(mutation.bad_mutator_skill_type_id, Some(9));
    assert_eq!(mutation.good_mutator_skill_type_id, Some(8));
    assert_eq!(mutation.input_item_meta_level_sum, 6);
    assert_eq!(mutation.can_ensure_good_attribute_count, 1);
    assert_eq!(mutation.renew_quantity, 3);
    let fusion_row = || DynamicItemRow { key: Some("1".into()), data: fusion.to_string() };
    for missing in [7, 8, 9] {
        assert!(DynamicItems::index(vec![fusion_row()], |id| id != missing, |_| true, |_| Some(true)).get(1).is_none());
    }
    let row = || DynamicItemRow { key: Some("1".into()), data: definition().to_string() };
    let valid = DynamicItems::index(vec![row()], |_| true, |_| true, |_| Some(true));
    assert!(valid.get(1).is_some());
    let missing_type = DynamicItems::index(vec![row()], |id| id != 4, |_| true, |_| Some(true));
    assert!(missing_type.get(1).is_none());
    let missing_attribute = DynamicItems::index(vec![row()], |_| true, |id| id != 10, |_| Some(true));
    assert!(missing_attribute.get(1).is_none());
    let duplicate = DynamicItems::index(vec![row(), row()], |_| true, |_| true, |_| Some(true));
    assert!(duplicate.get(1).is_none());
    let mut reversed = definition();
    reversed["attributeIDs"]["10"]["min"] = json!(2);
    reversed["attributeIDs"]["10"]["max"] = json!(1.5);
    let reversed_row = DynamicItemRow { key: Some("1".into()), data: reversed.to_string() };
    let indexed = DynamicItems::index(vec![reversed_row], |_| true, |_| true, |_| Some(true));
    let mutation = indexed.get(1).expect("reversed endpoints stay indexed");
    assert_eq!(mutation.result_type(2), Some(4));
    assert_eq!((mutation.attributes[&10].min, mutation.attributes[&10].max), (2.0, 1.5));
}
