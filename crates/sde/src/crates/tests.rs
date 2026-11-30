use super::*;

fn native(id: i32) -> native::NativeDefinition {
    native::NativeDefinition {
        type_id: id, source_keys: vec![format!("row-{id}")], splash: String::new(),
        ordinary_present: false, custom_present: false, ordinary: Vec::new(), custom: Vec::new(),
        special: false, ambiguous: false, malformed: false, reference_count: 0,
        missing_fields: 0, empty_fields: 0,
    }
}

fn reward(id: i32, quantity: i64) -> native::NativeReward {
    native::NativeReward { type_id: id, quantity, soulbound: false }
}

#[test]
fn native_only_definitions_and_refusals_remain_visible() {
    let mut choice = native(1);
    choice.custom = vec![reward(10, 2), reward(11, 3)];
    choice.custom_present = true;
    let empty = native(2);
    let mut choices = Vec::new();
    for id in 7..=9 {
        let mut definition = native(id);
        definition.custom_present = true;
        definition.custom.push(reward(10, 1));
        choices.push(definition);
    }
    let mut special = native(3);
    special.special = true;
    let mut ambiguous = native(4);
    ambiguous.ambiguous = true;
    let mut malformed = native(5);
    malformed.malformed = true;
    let unknown = native(6);
    let mut definitions = vec![choice, empty, special, ambiguous, malformed, unknown];
    definitions.extend(choices);
    let catalogue = Crates::compose(native::NativeCatalogue {
        definitions,
        untyped_rows: vec!["untyped".into()],
    }, BTreeMap::new(), |id| id != 6);
    assert_eq!(catalogue.iter().map(|d| d.type_id).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6, 7, 8, 9]);
    let choice = catalogue.get(1).unwrap();
    assert_eq!(choice.preview(true, None), Ok(vec![(10, 2), (11, 3)]));
    assert_eq!(choice.preview(false, None), Ok(vec![]));
    assert!(!choice.sale_supported());
    assert_eq!(catalogue.get(2).unwrap().preview(false, None), Ok(vec![]));
    assert_eq!(catalogue.get(3).unwrap().preview(false, None), Err(Unavailable::Metadata));
    assert_eq!(catalogue.get(4).unwrap().preview(true, None), Err(Unavailable::Ambiguous));
    for id in 7..=9 {
        assert_eq!(catalogue.get(id).unwrap().preview(true, None), Ok(vec![(10, 1)]));
    }
    assert!(catalogue.get(12).is_none());
    assert_eq!(catalogue.get(5).unwrap().preview(false, None), Err(Unavailable::Malformed));
    assert_eq!(catalogue.get(6).unwrap().preview(false, None), Err(Unavailable::UnknownType));
}

