//! Pure validation and milestone arithmetic, without server fixtures or runtime providers.
use super::*;

#[test]
fn text_units_match_narrow_python_unicode() {
    for (text, expected) in [("", 0), ("a", 1), ("\u{4e2d}", 1), ("\u{1f680}", 2), ("a\u{301}", 2)] {
        assert_eq!(text_units(text), expected);
    }
}
#[test]
fn diamond_prerequisites_merge_to_highest_level_and_keep_zero() {
    let graph = BTreeMap::from([(1, vec![(2, 1), (3, 1), (5, 0)]), (2, vec![(4, 2)]), (3, vec![(4, 4)])]);
    let required = required_with(1, None, |id| graph.get(&id).into_iter().flatten().copied());
    assert_eq!(required, BTreeMap::from([(2, 1), (3, 1), (4, 4), (5, 0)]));
}
#[test]
fn synthetic_published_hidden_and_obsolete_skills_are_rejected() {
    for (group, obsolete) in [(Some(GROUP_CLOUD_COMPUTING), 0.0), (None, 1.0)] {
        assert!(!valid_skill_metadata(Some(CATEGORY_SKILL), group, Some(true), obsolete, false));
        assert!(!sequence_with(&[1], &[1],
            |_| valid_skill_metadata(Some(CATEGORY_SKILL), group, Some(true), obsolete, false),
            |_| std::iter::empty()));
    }
    assert!(sequence_with(&[1], &[1],
        |_| valid_skill_metadata(Some(CATEGORY_SKILL), None, Some(true), 0.0, false),
        |_| std::iter::empty()));
}

#[test]
fn cyclic_published_targets_and_steps_are_rejected() {
    assert!(!target_metadata(Some(true), true));
    assert!(target_metadata(Some(true), false));
    assert!(!valid_skill_metadata(Some(CATEGORY_SKILL), None, Some(true), 0.0, true));
    assert!(!sequence_with(&[1], &[0],
        |_| valid_skill_metadata(Some(CATEGORY_SKILL), None, Some(true), 0.0, true),
        |_| std::iter::once((1, 1))));
    let graph = BTreeMap::from([(1, vec![(2, 1)]), (2, vec![(1, 2)])]);
    assert_eq!(required_with(1, None, |id| graph.get(&id).into_iter().flatten().copied()), BTreeMap::from([(1, 2), (2, 1)]));
}

#[test]
fn synthetic_rules_and_progress_differential_cases() {
    let id = 1;
    let rank = 1.0;
    let goal = crate::skills::formulas::sp_for_level(rank, 2);
    let metadata = |_: &[i32]| vec![serde_json::json!({
        "type_id": id, "category": CATEGORY_SKILL, "group": null, "published": true,
        "obsolete": 0, "rank": rank, "prerequisites": []
    })];
    let mut cases = Vec::new();
    let empty_skills = BTreeMap::new();
    let zero_requirements = BTreeMap::from([(1, 0)]);
    let zero = super::super::progress::evaluate_requirements(&zero_requirements, |_| 1.0, &empty_skills, &[], &BTreeMap::new(), 0);
    assert_eq!(zero, (0, 0, 0, true));
    assert_eq!(super::super::progress::evaluate_requirements(&BTreeMap::new(), |_| 1.0, &empty_skills, &[], &BTreeMap::new(), 0), (0, 0, 0, false));
    let graph = BTreeMap::from([(1, vec![(2, 1), (3, 1), (5, 0)]), (2, vec![(4, 2)]), (3, vec![(4, 4)])]);
    let diamond = required_with(1, None, |id| graph.get(&id).into_iter().flatten().copied());
    // Synthetic metadata: these published variants are absent from the locked SDE.
    for (name, group, obsolete) in [
        ("synthetic_hidden", Some(GROUP_CLOUD_COMPUTING), 0.0),
        ("synthetic_obsolete", None, 1.0),
    ] {
        let synthetic_id = 1;
        let result = sequence_with(&[synthetic_id], &[1],
            |_| valid_skill_metadata(Some(CATEGORY_SKILL), group, Some(true), obsolete, false),
            |_| std::iter::empty());
        assert!(!result);
        cases.push(serde_json::json!({"id":name,"op":"sequence","types":[{
            "type_id":synthetic_id,"name":name,"category":CATEGORY_SKILL,"group":group,
            "published":true,"obsolete":obsolete,"rank":1.0,"prerequisites":[]
        }],"inputs":{"steps":[[synthetic_id,1]]},"result":result,"fixture":"synthetic metadata"}));
    }
    let synthetic_types: Vec<_> = (1..=5).map(|node| serde_json::json!({
        "type_id":node,"category":CATEGORY_SKILL,"group":null,"published":true,"obsolete":0,
        "rank":1.0,"prerequisites":graph.get(&node).cloned().unwrap_or_default()
    })).collect();
    cases.push(serde_json::json!({"id":"diamond_max","op":"required","types":synthetic_types,
        "graph":graph.iter().map(|(k,v)| (*k,v)).collect::<Vec<_>>(),
        "inputs":{"type_id":1,"level":null},"result":diamond.into_iter().collect::<Vec<_>>()}));
    for (name, requirements, trained, queue_level, expert_level) in [
        ("empty", BTreeMap::new(), BTreeMap::new(), 0, 0),
        ("zero_only", BTreeMap::from([(id, 0)]), BTreeMap::new(), 0, 0),
        ("partial_queue_lower", BTreeMap::from([(id, 2)]), BTreeMap::from([(id, infinity_storage::dao::skills::training::Skill { type_id:id, level:1, skill_points:goal / 2 })]), 1, 0),
        ("partial_queue_above", BTreeMap::from([(id, 2)]), BTreeMap::from([(id, infinity_storage::dao::skills::training::Skill { type_id:id, level:1, skill_points:goal / 2 })]), 5, 0),
        ("expert_not_trained", BTreeMap::from([(id, 2)]), BTreeMap::new(), 0, 5),
        ("full", BTreeMap::from([(id, 2)]), BTreeMap::from([(id, infinity_storage::dao::skills::training::Skill { type_id:id, level:2, skill_points:goal })]), 0, 0),
    ] {
        let queued = if queue_level == 0 { BTreeMap::new() } else { BTreeMap::from([(id, queue_level)]) };
        let result = super::super::progress::evaluate_requirements(&requirements, |_| rank, &trained, &[], &queued, 0);
        let expected = match name {
            "empty" => (0, 0, 0, false),
            "zero_only" => (0, 0, 0, true),
            "partial_queue_lower" => (goal, goal / 2, 0, false),
            "partial_queue_above" => (goal, goal / 2, goal - goal / 2, false),
            "expert_not_trained" => (goal, 0, 0, false),
            "full" => (goal, goal, 0, true),
            _ => unreachable!(),
        };
        assert_eq!(result, expected, "{name}");
        let trained_inputs: Vec<_> = trained.iter().map(|(id, skill)| (*id, skill.level, skill.skill_points)).collect();
        cases.push(serde_json::json!({"id":name,"op":"progress","types":metadata(&[id]),
            "inputs":{"requirements":requirements.into_iter().collect::<Vec<_>>(),"trained":trained_inputs,
                "queue":[],"queued":queued.into_iter().collect::<Vec<_>>(),"now":0,"expert_level":expert_level},
            "result":{"required_sp":result.0,"trained_sp":result.1,"queued_sp":result.2,"completed":result.3}}));
    }
    let row = infinity_storage::dao::skills::queue::QueueEntry { position:0, type_id:id, to_level:2,
        start_sp:0, dest_sp:goal, start_time:Some(0), end_time:Some(100) };
    let estimated = super::super::progress::evaluate_requirements(&BTreeMap::from([(id,2)]), |_| rank,
        &BTreeMap::new(), std::slice::from_ref(&row), &BTreeMap::from([(id,2)]), 50);
    assert_eq!(estimated, (goal, goal / 2, goal - goal / 2, false));
    cases.push(serde_json::json!({"id":"estimated_partial","op":"progress","types":metadata(&[id]),
        "inputs":{"requirements":[[id,2]],"trained":[],"queue":[{"position":0,"type_id":id,"to_level":2,
            "start_sp":0,"dest_sp":goal,"start_time":0,"end_time":100}],"queued":[[id,2]],"now":50,"expert_level":0},
        "result":{"required_sp":estimated.0,"trained_sp":estimated.1,"queued_sp":estimated.2,"completed":estimated.3}}));
    for (name, text, limit) in [
        ("name_50_astral", "🚀".repeat(25), MAX_NAME),
        ("name_51_astral_bmp", format!("{}\u{4e2d}", "\u{1f680}".repeat(25)), MAX_NAME),
        ("description_1000_combining", "a\u{301}".repeat(500), MAX_DESCRIPTION),
        ("description_1001_combining", format!("{}a", "a\u{301}".repeat(500)), MAX_DESCRIPTION),
        ("name_50_bmp", "\u{4e2d}".repeat(50), MAX_NAME),
        ("name_51_bmp", "\u{4e2d}".repeat(51), MAX_NAME),
        ("name_51_straddling", format!("{}\u{1f680}", "\u{4e2d}".repeat(49)), MAX_NAME),
        ("description_1000_bmp", "\u{4e2d}".repeat(1000), MAX_DESCRIPTION),
        ("description_1001_bmp", "\u{4e2d}".repeat(1001), MAX_DESCRIPTION),
        ("description_1000_astral", "🚀".repeat(500), MAX_DESCRIPTION),
        ("description_1001_astral_bmp", format!("{}\u{4e2d}", "\u{1f680}".repeat(500)), MAX_DESCRIPTION),
        ("description_1001_straddling", format!("{}\u{1f680}", "\u{4e2d}".repeat(999)), MAX_DESCRIPTION),
    ] {
        cases.push(serde_json::json!({"id":name,"op":"unicode","types":[],
            "inputs":{"text":text,"limit":limit},"result":{"count":text_units(&text)},
            "note":"UTF-16 code units from the same helper used by personal create and set_field"}));
    }
    assert_eq!(text_units("🚀"), 2);
    assert_eq!(text_units("a\u{301}"), 2);
    println!("{}", serde_json::json!({"cases":cases}));
}
