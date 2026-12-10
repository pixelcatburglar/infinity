use super::*;

fn native(id: i32) -> native::NativeDefinition {
    native::NativeDefinition {
        type_id: id, source_keys: vec![format!("row-{id}")], splash: String::new(),
        ordinary_present: false, custom_present: false, ordinary: Vec::new(), custom: Vec::new(),
        special: false, ambiguous: false, malformed: false, reference_count: 0, race_based: false,
        missing_fields: 0, empty_fields: 0,
        fittings: Vec::new(), skill_bundle: None,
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
    assert!(choice.sale_supported());
    assert_eq!(choice.choices(), Ok(vec![
        Choice { type_id: 10, quantity: 2, soulbound: false },
        Choice { type_id: 11, quantity: 3, soulbound: false },
    ]));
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


#[test]
fn choices_preserve_binding_and_refuse_incomplete_or_ambiguous_catalogues() {
    let mut bound = native(1);
    bound.custom = vec![native::NativeReward { type_id: 10, quantity: 5, soulbound: true }];
    let mut referenced = native(2);
    referenced.custom = vec![reward(10, 1)];
    referenced.reference_count = 1;
    let mut duplicate = native(3);
    duplicate.custom = vec![reward(10, 1), reward(10, 2)];
    let catalogue = Crates::compose(native::NativeCatalogue {
        definitions: vec![bound, referenced, duplicate], untyped_rows: vec![],
    }, BTreeMap::new(), |_| true);
    assert_eq!(catalogue.get(1).unwrap().choices(), Ok(vec![
        Choice { type_id: 10, quantity: 5, soulbound: true },
    ]));
    assert!(catalogue.get(1).unwrap().sale_supported());
    for (id, reason) in [(2, Unavailable::Metadata), (3, Unavailable::Ambiguous)] {
        assert_eq!(catalogue.get(id).unwrap().choices(), Err(reason));
        assert!(!catalogue.get(id).unwrap().sale_supported());
    }
}

#[test]
fn ordinary_native_lists_require_complete_nonchoice_nonrace_definitions() {
    let mut fixed = native(1);
    fixed.ordinary = vec![reward(10, 2)];
    let mut referenced = native(2);
    referenced.ordinary = vec![reward(10, 2)];
    referenced.reference_count = 1;
    let mut race = native(3);
    race.ordinary = vec![reward(10, 2)];
    race.race_based = true;
    let mut choice = native(4);
    choice.ordinary = vec![reward(10, 2)];
    choice.custom = vec![reward(11, 1)];
    let catalogue = Crates::compose(native::NativeCatalogue {
        definitions: vec![fixed, referenced, race, choice], untyped_rows: vec![],
    }, BTreeMap::new(), |_| true);
    assert_eq!(catalogue.get(1).unwrap().ordinary_rewards(), Ok(vec![
        Choice { type_id: 10, quantity: 2, soulbound: false },
    ]));
    for id in 2..=4 {
        let definition = catalogue.get(id).unwrap();
        assert_eq!(definition.preview(false, None), Ok(vec![(10, 2)]));
        assert_eq!(definition.ordinary_rewards(), Err(Unavailable::Metadata));
    }
}
