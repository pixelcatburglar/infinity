use infinity_social::skill_plans::validation::{valid_skill, sequence, target, required};
use infinity_core::consts::CATEGORY_SKILL;
use std::collections::BTreeMap;
#[path = "tests/snapshot.rs"]
mod snapshot;

#[path = "tests/audit.rs"]
mod audit;


#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database"]
async fn sql_and_rust_text_units_agree_at_boundaries() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    for text in [
        String::new(), "a".into(), "中".into(), "🚀".into(), "a\u{301}".into(),
        "中".repeat(50), "中".repeat(51), "🚀".repeat(25),
        format!("{}中", "🚀".repeat(25)), format!("{}🚀", "中".repeat(49)),
        "中".repeat(1000), "中".repeat(1001), "🚀".repeat(500),
        format!("{}中", "🚀".repeat(500)), format!("{}🚀", "中".repeat(999)),
        "a\u{301}".repeat(500), format!("{}a", "a\u{301}".repeat(500)),
    ] {
        let row = db.query_one("SELECT game.skill_plan_text_units($1) AS units", &[&text]).await.unwrap();
        assert_eq!(row.get::<_, i32>("units") as usize, text.encode_utf16().count(), "{text:?}");
    }
}



#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn production_rules_and_differential_cases() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = &crate::sde::load(&db).await.unwrap();
    let skill = sde.types.iter().filter(|ty| valid_skill(sde, ty.type_id) && sde.skill_plans.requirements(ty.type_id).is_empty()).min_by_key(|ty| ty.type_id).unwrap();
    let id = skill.type_id;
    let rank = infinity_social::skills::training::skill_type(sde, id).rank;
    assert!(sequence(sde, &[], &[]));
    assert!(sequence(sde, &[id, id], &[1, 2]));
    assert!(sequence(sde, &[id, id, id], &[1, 0, 2]));
    assert!(!sequence(sde, &[id, id], &[0, 0]));
    assert!(!sequence(sde, &[id, id], &[1, 1]));
    assert!(!sequence(sde, &[id], &[2]));
    assert!(target(sde, id, Some(1)));
    assert!(!target(sde, id, Some(0)));
    assert_eq!(required(sde, id, Some(2)).unwrap().get(&id), Some(&2));
    let goal = infinity_social::skills::formulas::sp_for_level(rank, 2);
    let trained = BTreeMap::from([(id, infinity_storage::dao::skills::training::Skill { type_id: id, level: 1, skill_points: goal / 2 })]);
    let queued = BTreeMap::from([(id, 5)]);
    let milestone = || infinity_storage::dao::skills::plan_milestones::Milestone { milestone_id: vec![1; 16], plan_id: vec![2; 16], kind: "skill".into(), type_id: id, level: Some(2), description: String::new() };
    let observed = snapshot::snapshot(&db, sde, milestone(), &trained, &queued).await;
    assert!(!observed.completed);
    assert_eq!(observed.required_sp, goal);
    assert_eq!(observed.trained_sp, goal / 2);
    assert_eq!(observed.queued_sp, goal - goal / 2);
    let full = BTreeMap::from([(id, infinity_storage::dao::skills::training::Skill { type_id: id, level: 2, skill_points: goal })]);
    assert!(snapshot::snapshot(&db, sde, milestone(), &full, &queued).await.completed);
    let empty = infinity_storage::dao::skills::plan_milestones::Milestone { level: None, kind: "type".into(), ..milestone() };
    assert!(!snapshot::snapshot(&db, sde, empty, &full, &queued).await.completed);
    let lower_queue = snapshot::snapshot(&db, sde, milestone(), &trained, &BTreeMap::from([(id, 1)])).await;
    assert_eq!((lower_queue.required_sp, lower_queue.trained_sp, lower_queue.queued_sp, lower_queue.completed), (goal, goal / 2, 0, false));
    let untrained = snapshot::snapshot(&db, sde, milestone(), &BTreeMap::new(), &BTreeMap::new()).await;
    assert_eq!((untrained.required_sp, untrained.trained_sp, untrained.queued_sp, untrained.completed), (goal, 0, 0, false));
    // A bounded active interval with already banked points gives an exact,
    // wall-clock-independent persisted projection. Mid-interval interpolation
    // itself remains an exact-time private lower test.
    let now = infinity_core::time::filetime_now();
    let active = infinity_storage::dao::skills::queue::QueueEntry { position: 0, type_id: id, to_level: 2,
        start_sp: goal / 2, dest_sp: goal / 2, start_time: Some(now), end_time: Some(now + infinity_core::consts::FILETIME_DAY) };
    let estimated = snapshot::snapshot_with_queue(&db, sde, milestone(), &BTreeMap::new(), &BTreeMap::from([(id, 2)]), Some(active)).await;
    assert_eq!((estimated.required_sp, estimated.trained_sp, estimated.queued_sp, estimated.completed), (goal, goal / 2, goal - goal / 2, false));
    // Every case carries the complete transitive metadata it needs; edges and maps
    // are arrays of numeric pairs rather than JSON objects with stringified keys.
    let metadata = |roots: &[i32]| {
        let mut pending = roots.to_vec();
        let mut nodes = BTreeMap::new();
        while let Some(node) = pending.pop() {
            if nodes.contains_key(&node) { continue; }
            let ty = sde.types.get(node).expect("fixture type exists");
            let edges = sde.skill_plans.requirements(node).to_vec();
            pending.extend(edges.iter().map(|(id, _)| *id));
            nodes.insert(node, serde_json::json!({
                "type_id": node, "name": ty.name, "category": ty.category_id,
                "group": ty.group_id, "published": ty.published,
                "obsolete": sde.types.attribute(node, 2450).unwrap_or(0.0),
                "rank": infinity_social::skills::training::skill_type(sde, node).rank,
                "prerequisites": edges
            }));
        }
        nodes.into_values().collect::<Vec<_>>()
    };
    let mut cases = Vec::new();
    let mut add_sequence = |name: &str, steps: Vec<(i32, i32)>| {
        let (ids, levels): (Vec<_>, Vec<_>) = steps.iter().copied().unzip();
        cases.push(serde_json::json!({"id":name,"op":"sequence","types":metadata(&ids),
            "inputs":{"steps":steps},"result":sequence(sde,&ids,&levels)}));
    };
    for (name, levels) in [
        ("empty_sequence", vec![]), ("ordered", vec![1, 2]),
        ("marker_before", vec![0, 1]), ("marker_after", vec![1, 0, 2]),
        ("duplicate_zero", vec![0, 0]), ("duplicate", vec![1, 1]),
        ("missing_level", vec![2]), ("reverse_level", vec![2, 1]),
    ] { add_sequence(name, levels.into_iter().map(|level| (id, level)).collect()); }
    let dependent = sde.types.iter().filter(|ty| {
        let edges = sde.skill_plans.requirements(ty.type_id);
        valid_skill(sde, ty.type_id) && edges.len() == 1 && edges[0].1 == 1
            && valid_skill(sde, edges[0].0) && sde.skill_plans.requirements(edges[0].0).is_empty()
    }).min_by_key(|ty| ty.type_id).expect("simple prerequisite fixture");
    let prerequisite = sde.skill_plans.requirements(dependent.type_id)[0].0;
    add_sequence("prerequisite_ordered", vec![(prerequisite, 1), (dependent.type_id, 1)]);
    add_sequence("prerequisite_missing", vec![(dependent.type_id, 1)]);
    add_sequence("prerequisite_reverse", vec![(dependent.type_id, 1), (prerequisite, 1)]);
    add_sequence("marker_missing_prerequisite", vec![(dependent.type_id, 0)]);
    add_sequence("marker_before_prerequisite_then_positive", vec![(dependent.type_id, 0), (prerequisite, 1), (dependent.type_id, 1)]);
    add_sequence("marker_before_prerequisite_without_positive", vec![(dependent.type_id, 0), (prerequisite, 1)]);
    assert!(!sequence(sde, &[dependent.type_id], &[0]));
    assert!(sequence(sde, &[dependent.type_id, prerequisite, dependent.type_id], &[0, 1, 1]));
    assert!(!sequence(sde, &[dependent.type_id, prerequisite], &[0, 1]));
    for (name, predicate) in [("unpublished", 2), ("non_skill", 3)] {
        let ty = sde.types.iter().filter(|ty| match predicate {
            2 => ty.category_id == Some(CATEGORY_SKILL) && ty.published != Some(true),
            _ => ty.category_id != Some(CATEGORY_SKILL),
        }).min_by_key(|ty| ty.type_id).expect("rejected fixture type");
        add_sequence(name, vec![(ty.type_id, 1)]);
    }
    let mut independent: Vec<_> = sde.types.iter().filter(|ty| valid_skill(sde, ty.type_id)
        && sde.skill_plans.requirements(ty.type_id).is_empty()).map(|ty| ty.type_id).collect();
    independent.sort_unstable();
    assert!(independent.len() >= 31, "need 31 independent skills for step boundary");
    let boundary: Vec<_> = independent[..31].iter().flat_map(|id| (1..=5).map(move |level| (*id, level))).collect();
    for n in [150, 151] {
        add_sequence(&format!("steps_{n}"), boundary[..n].to_vec());
    }
    drop(add_sequence);
    let unavailable = cases.iter_mut().find(|case| case["id"] == "marker_before_prerequisite_without_positive").unwrap();
    unavailable["client_exception_expected"] = serde_json::json!(true);
    unavailable["source_evidence"] = serde_json::json!("skillPlanValidation.py:244-290 prerequisite and skill ordering; exception expectation requires runner confirmation");
    for level in [0, 1, 5, 6] {
        cases.push(serde_json::json!({"id":format!("skill_target_{level}"),"op":"target","types":metadata(&[id]),
            "inputs":{"type_id":id,"level":level},"result":target(sde,id,Some(level))}));
    }
    let asteroid = sde.types.iter().filter(|t| t.category_id == Some(infinity_core::consts::CATEGORY_ASTEROID) && t.published == Some(true)).min_by_key(|t| t.type_id).unwrap().type_id;
    let no_prereq = sde.types.iter().filter(|t| t.category_id != Some(CATEGORY_SKILL)
        && t.category_id != Some(infinity_core::consts::CATEGORY_ASTEROID) && t.published == Some(true)
        && sde.skill_plans.requirements(t.type_id).is_empty()).min_by_key(|t| t.type_id).unwrap().type_id;
    let citizen = sde.types.iter().filter(|t| t.name.as_deref() == Some("Citizen Miner") && t.published == Some(true)
        && sde.skill_plans.requirements(t.type_id).iter().any(|(_, level)| *level == 0))
        .min_by_key(|t| t.type_id).expect("published Citizen Miner with native zero edge").type_id;
    for (name, type_id) in [("skill_type", id), ("asteroid", asteroid), ("no_prerequisites", no_prereq), ("citizen_miner", citizen)] {
        cases.push(serde_json::json!({"id":name,"op":"target","types":metadata(&[type_id]),
            "inputs":{"type_id":type_id,"level":null},"result":target(sde,type_id,None)}));
        let result: Vec<_> = required(sde,type_id,None).unwrap().into_iter().collect();
        cases.push(serde_json::json!({"id":format!("{name}_required"),"op":"required","types":metadata(&[type_id]),
            "graph":metadata(&[type_id]),"inputs":{"type_id":type_id,"level":null},"result":result}));
    }
    for level in 0..=5 {
        cases.push(serde_json::json!({"id":format!("points_{level}"),"op":"points","types":metadata(&[id]),
            "inputs":{"type_id":id,"rank":rank,"level":level},
            "result":infinity_social::skills::formulas::sp_for_level(rank,level)}));
    }
    let citizen_snapshot = snapshot::snapshot(&db, sde,
        infinity_storage::dao::skills::plan_milestones::Milestone { level:None, kind:"type".into(), type_id:citizen, ..milestone() },
        &BTreeMap::new(), &BTreeMap::new()).await;
    assert_eq!((citizen_snapshot.required_sp, citizen_snapshot.trained_sp, citizen_snapshot.queued_sp, citizen_snapshot.completed), (0,0,0,true));
    cases.push(serde_json::json!({"id":"citizen_miner_progress","op":"progress","types":metadata(&[citizen]),
        "graph":metadata(&[citizen]),"inputs":{"type_id":citizen,"level":null,"trained":[],"queue":[],"queued":[],"now":0},
        "result":{"required_sp":citizen_snapshot.required_sp,"trained_sp":citizen_snapshot.trained_sp,
            "queued_sp":citizen_snapshot.queued_sp,"completed":citizen_snapshot.completed}}));
    println!("{}", serde_json::json!({"cases":cases}));
}
