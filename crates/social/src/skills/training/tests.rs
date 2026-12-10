//! Pure skill business assertions without server runtime fixtures.
use super::*;
#[test]
fn malformed_queue_maps_are_refused_without_becoming_aborts() {
    let bad = [
        Value::None,
        Value::Dict(vec![(Value::Int(0), Value::tuple([Value::Int(1)]))]),
        Value::Dict(vec![(Value::Bool(false), Value::tuple([Value::Int(1), Value::Int(1)]))]),
        Value::Dict(vec![(Value::Int(-1), Value::tuple([Value::Int(1), Value::Int(1)]))]),
        Value::Dict(vec![(Value::Int(0), Value::tuple([Value::Int(1), Value::Int(1)])), (Value::Int(0), Value::tuple([Value::Int(2), Value::Int(1)]))]),
    ];
    for value in bad {
        assert!(matches!(parse_queue(&value), Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_QUEUE_INVALID_POSITION));
    }
    assert!(matches!(parse_queue(&Value::Dict(vec![])), Ok(entries) if entries.is_empty()));
    let entries = (0..151).map(|i| (Value::Int(i), Value::tuple([Value::Int(1), Value::Int(1)]))).collect();
    assert!(matches!(parse_queue(&Value::Dict(entries)), Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_QUEUE_TOO_MANY));
}

#[test]
fn queue_wire_preserves_optional_filetimes() {
    let rows = [
        queue_dao::QueueEntry { position: 0, type_id: 42, to_level: 1, start_sp: 10, dest_sp: 20, start_time: None, end_time: None },
        queue_dao::QueueEntry { position: 1, type_id: 43, to_level: 2, start_sp: 20, dest_sp: 30, start_time: Some(132_000_000_000_000_000), end_time: Some(132_000_000_600_000_000) },
        queue_dao::QueueEntry { position: 2, type_id: 44, to_level: 3, start_sp: 30, dest_sp: 40, start_time: Some(132_000_000_600_000_000), end_time: None },
    ];
    let expected = Value::List(vec![
        keyval([("queuePosition", Value::Int(0)), ("trainingTypeID", Value::Int(42)), ("trainingToLevel", Value::Int(1)), ("trainingStartSP", Value::Int(10)), ("trainingDestinationSP", Value::Int(20)), ("trainingStartTime", Value::None), ("trainingEndTime", Value::None)]),
        keyval([("queuePosition", Value::Int(1)), ("trainingTypeID", Value::Int(43)), ("trainingToLevel", Value::Int(2)), ("trainingStartSP", Value::Int(20)), ("trainingDestinationSP", Value::Int(30)), ("trainingStartTime", Value::Int(132_000_000_000_000_000)), ("trainingEndTime", Value::Int(132_000_000_600_000_000))]),
        keyval([("queuePosition", Value::Int(2)), ("trainingTypeID", Value::Int(44)), ("trainingToLevel", Value::Int(3)), ("trainingStartSP", Value::Int(30)), ("trainingDestinationSP", Value::Int(40)), ("trainingStartTime", Value::Int(132_000_000_600_000_000)), ("trainingEndTime", Value::None)]),
    ]);
    assert_eq!(queue_value(&rows), expected);
}
#[test]
fn queue_validation_checks_skills_and_capacity() {
    use infinity_core::messages as m;
    use infinity_sde::{rows::{types::TypeRow, skill_plans::SkillPlanRow}, types::Types, skill_plans::SkillPlans};
    let mut sde = infinity_sde::testing::empty(b"", r#"{"arc_path_half_angle_proxy":15.0,"weapons":[{"type_id":1,"classification":"cylinder","mode":"point","guid_family":"SWDamageBeam"}]}"#);
    let ids: Vec<i32> = (1..=31).collect();
    let rows = ids.iter().map(|&type_id| TypeRow {
        type_id, group_id: None, category_id: Some(CATEGORY_SKILL), ship_class: None, name: None, lower_name: None,
        mass: None, capacity: None, volume: None, radius: None, portion_size: None,
        base_price: None, published: Some(true), market_group_id: None, race_id: None, icon_id: None, meta_level: None,
    }).collect();
    sde.types = Types::from_rows(rows, vec![], vec![], vec![], vec![], vec![]);
    sde.skill_plans = SkillPlans::from_rows(vec![], vec![SkillPlanRow { key: Some("2".into()), data: r#"{"_key":2,"1":1}"#.into() }], vec![], |id| ids.contains(&id)).unwrap();
    assert_eq!(ids.len(), 31);
    let current: HashMap<_, _> = ids.iter().map(|&id| (id, (0, 1))).collect();
    let skill = i64::from(ids[0]);
    let error = |entries: &[(i64, i64, i64)]| match validate_queue(&sde, entries, &current) {
        Err(CallError::User { msg, .. }) => msg,
        _ => panic!("expected queue refusal"),
    };
    assert_eq!(error(&[(0, i64::from(i32::MAX), 1)]), m::MSG_QUEUE_SKILL_NOT_UPLOADED);
    assert_eq!(error(&[(0, skill, 0)]), m::MSG_QUEUE_PREVIOUSLY_TRAINED);
    assert_eq!(error(&[(0, skill, i64::from(MAX_SKILL_LEVEL) + 1)]), m::MSG_QUEUE_PAST_MAXIMUM);
    assert_eq!(error(&[(0, skill, 2)]), m::MSG_QUEUE_LEVELS_OUT_OF_ORDER);
    assert_eq!(error(&[(0, skill, 1), (1, skill, 1)]), m::MSG_QUEUE_ALREADY_PRESENT);
    let mut entries = Vec::new();
    for &id in &ids[..30] {
        for level in 1..=MAX_SKILL_LEVEL {
            entries.push((entries.len() as i64, i64::from(id), i64::from(level)));
        }
    }
    assert!(validate_queue(&sde, &entries, &current).is_ok());
    entries.push((entries.len() as i64, i64::from(ids[30]), 1));
    assert_eq!(error(&entries), m::MSG_QUEUE_TOO_MANY);
    let (dependent, required, required_level) = sde.types.iter().filter(|t| t.category_id == Some(CATEGORY_SKILL)).find_map(|t| {
        let mut requirements = super::super::requirements::requirements(&sde, t.type_id);
        let (required, level) = requirements.next()?;
        (requirements.next().is_none() && required != t.type_id && level == 1 && sde.types.get(required).is_some_and(|r| r.category_id == Some(CATEGORY_SKILL))).then_some((t.type_id, required, level))
    }).expect("SDE must contain a level-one skill prerequisite");
    let prerequisite_state = HashMap::from([(dependent, (0, 0)), (required, (0, 1))]);
    let dependent_entry = (0, i64::from(dependent), 1);
    assert!(matches!(validate_queue(&sde, &[dependent_entry], &prerequisite_state), Err(CallError::User { msg, .. }) if msg == m::MSG_QUEUE_BEFORE_REQUIREMENTS));
    let later = [(0, i64::from(dependent), 1), (1, i64::from(required), i64::from(required_level))];
    assert!(matches!(validate_queue(&sde, &later, &prerequisite_state), Err(CallError::User { msg, .. }) if msg == m::MSG_QUEUE_AFTER_DEPENDENTS));
    let zero: HashMap<_, _> = CHAR_ATTRIBUTES.iter().map(|&id| (id, 0.0)).collect();
    let positive: HashMap<_, _> = CHAR_ATTRIBUTES.iter().map(|&id| (id, 20.0)).collect();
    let mut rows = [
        queue_dao::QueueEntry { position: 0, type_id: ids[0], to_level: 1, start_sp: 0, dest_sp: 100_000, start_time: Some(1), end_time: Some(2) },
        queue_dao::QueueEntry { position: 1, type_id: ids[1], to_level: 1, start_sp: 100_000, dest_sp: 200_000, start_time: Some(2), end_time: Some(3) },
    ];
    schedule_queue(&sde, &mut rows, &zero, Some(0)).unwrap();
    assert_eq!((rows[0].start_time, rows[0].end_time), (Some(0), None));
    assert_eq!((rows[1].start_time, rows[1].end_time), (None, None));
    schedule_queue(&sde, &mut rows, &positive, Some(0)).unwrap();
    let ticks = (100_000.0 / (20.0 + 20.0 / SECONDARY_ATTRIBUTE_DIVISOR) * infinity_core::consts::FILETIME_MINUTE as f64) as i64;
    assert_eq!((rows[0].start_time, rows[0].end_time), (Some(0), Some(ticks)));
    assert_eq!((rows[1].start_time, rows[1].end_time), (Some(ticks), Some(2 * ticks)));
    rows[1].start_sp = 200_000;
    schedule_queue(&sde, &mut rows[1..], &zero, Some(0)).unwrap();
    assert_eq!((rows[1].start_time, rows[1].end_time), (Some(0), Some(0)));
}

/// characterskills/util.py and SkillTrainingTimeCalculator duration vectors.
#[test]
fn training_schedule_matches_client_duration_cases() {
    use infinity_sde::{rows::types::{TypeRow, AttributeRow}, types::Types};
    let mut sde = infinity_sde::testing::empty(b"", r#"{"arc_path_half_angle_proxy":15.0,"weapons":[{"type_id":1,"classification":"cylinder","mode":"point","guid_family":"SWDamageBeam"}]}"#);
    let (primary, secondary) = (CHAR_ATTRIBUTES[0], CHAR_ATTRIBUTES[3]);
    let skill = 1;
    sde.types = Types::from_rows(vec![TypeRow {
        type_id: skill, group_id: None, category_id: Some(CATEGORY_SKILL), ship_class: None, name: None, lower_name: None,
        mass: None, capacity: None, volume: None, radius: None, portion_size: None,
        base_price: None, published: Some(true), market_group_id: None, race_id: None, icon_id: None, meta_level: None,
    }], vec![], vec![], vec![
        AttributeRow { type_id: skill, attribute_id: ATTR_PRIMARY, value: primary as f64 },
        AttributeRow { type_id: skill, attribute_id: ATTR_SECONDARY, value: secondary as f64 },
    ], vec![], vec![]);
    for (primary_value, secondary_value, remaining, expected) in [
        (20.0, 20.0, 1000, 20_000_000_000),
        (23.0, 23.0, 1000, 17_391_304_347),
        (25.0, 25.0, 1000, 16_000_000_000),
        (20.1, 20.2, 1000, 19_867_549_668),
        (17.0, 23.0, 1, 21_052_631),
        (20.0, 20.0, 0, 0),
    ] {
        let attrs = [(primary, primary_value), (secondary, secondary_value)].into_iter().collect();
        let mut row = queue_dao::QueueEntry { position: 0, type_id: skill, to_level: 1, start_sp: 0, dest_sp: remaining, start_time: None, end_time: None };
        assert_eq!(schedule(&sde, &mut row, &attrs, 0).unwrap(), Some(expected));
        assert_eq!(row.end_time, Some(expected));
    }
}
