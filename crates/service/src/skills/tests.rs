use super::*;
use infinity_storage::dao::skills::training::Skill;
use std::collections::BTreeMap;

fn skill(type_id: i32, level: i32, skill_points: i64) -> Skill {
    Skill { type_id, level, skill_points }
}

fn installation(type_id: i32, installed_at: i64, expires_at: i64) -> Installation {
    Installation { character_id: 1, type_id, installed_at, expires_at }
}

fn definitions(rows: &[(i32, &[(i32, i32)])]) -> BTreeMap<i32, Vec<(i32, i32)>> {
    rows.iter().map(|&(type_id, skills)| (type_id, skills.to_vec())).collect()
}

#[test]
fn project_uses_half_open_active_intervals() {
    let grants = definitions(&[(900, &[(10, 4)])]);
    let installations = [installation(900, 10, 20)];
    let at_start = project_core(&[], &installations, |type_id| {
        grants.get(&type_id).map(Vec::as_slice)
    }, 10);
    assert_eq!(at_start.level(10), 4);

    let at_end = project_core(&[], &installations, |type_id| {
        grants.get(&type_id).map(Vec::as_slice)
    }, 20);
    assert!(at_end.get(10).is_none());
}

#[test]
fn project_uses_maximum_overlap_and_falls_back_after_expiry() {
    let grants = definitions(&[
        (901, &[(10, 5)]),
        (902, &[(10, 3)]),
    ]);
    let installations = [
        installation(901, 10, 30),
        installation(902, 15, 40),
    ];
    let during_overlap = project_core(&[], &installations, |type_id| {
        grants.get(&type_id).map(Vec::as_slice)
    }, 25);
    assert_eq!(during_overlap.level(10), 5);

    let after_high_expires = project_core(&[], &installations, |type_id| {
        grants.get(&type_id).map(Vec::as_slice)
    }, 35);
    assert_eq!(after_high_expires.level(10), 3);
}

#[test]
fn project_distinguishes_virtual_only_from_trained_zero_and_preserves_skill_points() {
    let grants = definitions(&[(900, &[(11, 2)])]);
    let trained = [skill(10, 0, 123)];
    let snapshot = project_core(&trained, &[installation(900, 10, 20)], |type_id| {
        grants.get(&type_id).map(Vec::as_slice)
    }, 10);

    let real_zero = snapshot.get(10).expect("trained zero must remain present");
    assert_eq!(real_zero.trained.as_ref().map(|skill| skill.level), Some(0));
    assert_eq!(real_zero.trained.as_ref().map(|skill| skill.skill_points), Some(123));
    assert!(real_zero.virtual_level.is_none());

    let virtual_only = snapshot.get(11).expect("active grant must create a skill");
    assert!(virtual_only.trained.is_none());
    assert_eq!(virtual_only.virtual_level, Some(2));
}

#[test]
fn project_output_is_sorted_by_type_id() {
    let grants = definitions(&[(900, &[(20, 1)])]);
    let trained = [skill(30, 3, 0), skill(10, 2, 0)];
    let snapshot = project_core(&trained, &[installation(900, 10, 20)], |type_id| {
        grants.get(&type_id).map(Vec::as_slice)
    }, 10);
    let ids: Vec<_> = snapshot.iter().map(|(type_id, _)| type_id).collect();
    assert_eq!(ids, [10, 20, 30]);
}

#[test]
fn alpha_caps_training_preserves_dormant_rows_and_expert_override() {
    let mut sde = infinity_sde::testing::empty(b"", r#"{"arc_path_half_angle_proxy":1,"weapons":[{"type_id":1,"classification":"cylinder","mode":"point","guid_family":"SWDamageBeam"}]}"#);
    sde.clone_grades = infinity_sde::clone_grades::CloneGrades::from_rows(
        infinity_sde::clone_grades::ALPHA_RACES.into_iter().map(|race|
            format!(r#"{{"_key":{race},"skills":[{{"typeID":10,"level":3}}]}}"#)).collect(),
        |id| id == 10).unwrap();
    sde.expert_systems = infinity_sde::expert_systems::ExpertSystems::from_rows(
        vec![infinity_sde::rows::expert_systems::ExpertSystemRow {
            key: Some("900".into()),
            data: r#"{"_key":900,"durationDays":1,"skillsGranted":{"10":4,"11":2},"esHidden":false,"esRetired":false}"#.into(),
        }],
        |id| match id { 900 => Some(2100), 10 | 11 => Some(infinity_core::consts::CATEGORY_SKILL), _ => None },
    ).unwrap();
    let trained = [skill(10, 5, 256000), skill(11, 5, 256000)];
    let installations = [installation(900, 10, 30)];
    let grace = CloneState { race_id: 1, clone_grade: crate::subscriptions::OMEGA, grace_until: Some(20) };
    let omega = project_for_grade(&trained, &installations, &sde, CloneState::default(), 20);
    assert_eq!((omega.level(10), omega.level(11)), (5, 5));
    assert_eq!(project_for_grade(&trained, &installations, &sde, grace, 19).level(10), 5);
    let alpha = project_for_grade(&trained, &installations, &sde, grace, 20);
    assert_eq!((alpha.level(10), alpha.level(11)), (4, 2));
    assert_eq!(alpha.get(10).unwrap().trained_level, 3);
    assert_eq!(alpha.get(10).unwrap().trained.as_ref().unwrap().level, 5);
    assert_eq!(alpha.get(10).unwrap().trained.as_ref().unwrap().skill_points, 256000);
    let expired = project_for_grade(&trained, &installations, &sde, grace, 30);
    assert_eq!((expired.level(10), expired.level(11)), (3, 0));
    let restored = project_for_grade(&trained, &installations, &sde, CloneState::default(), 30);
    assert_eq!((restored.level(10), restored.level(11)), (5, 5));
    assert_eq!((trained[0].level, trained[0].skill_points), (5, 256000));
}
