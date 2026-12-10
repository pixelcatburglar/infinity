//! Licence preview behavior: partial-point refunds, prerequisite grants and stack continuation.
use super::*;

#[test]
fn stacked_licences_preserve_trained_value_and_refund_only_explicit_targets() {
    let mut sde = infinity_sde::testing::empty(b"", r#"{"arc_path_half_angle_proxy":15.0,"weapons":[{"type_id":1,"classification":"cylinder","mode":"point","guid_family":"SWDamageBeam"}]}"#);
    sde.skill_plans = infinity_sde::skill_plans::SkillPlans::from_rows(vec![], vec![
        infinity_sde::rows::skill_plans::SkillPlanRow { key: Some("3".into()), data: r#"{"_key":3,"1":1}"#.into() },
    ], vec![], |id| (1..=3).contains(&id)).unwrap();
    sde.rapid_licences = infinity_sde::rapid_licences::RapidLicences::from_rows(vec![
        r#"{"_key":1,"typeID":10,"skillLevels":[{"skillID":3,"level":2},{"skillID":2,"level":1}]}"#.into(),
    ], |id| id == 10, |id| (1..=3).contains(&id), &sde.skill_plans).unwrap();
    let target = formulas::sp_for_level(1.0, 2);
    let existing = BTreeMap::from([(3, (0, 100)), (2, (3, 9_000)), (1, (0, 50))]);
    let mut preview = Some(RapidLicencePreview { item_id: 100, licence_id: 10, remaining: 2, simulated_skills: existing, is_alpha: true, race_id: 1 });
    let first = advance(&sde, &mut preview, 100, 10, false).unwrap();
    assert_eq!(first.changes.iter().map(|change| (change.skill_id, change.from_level, change.to_level)).collect::<Vec<_>>(), vec![(3, 0, 2), (1, 0, 1)]);
    assert_eq!(first.return_skill_points, 350);
    assert!(first.alpha_restriction);
    let state = preview.as_ref().unwrap();
    assert_eq!(state.simulated_skills[&3], (2, target));
    assert_eq!(state.simulated_skills[&2], (3, 9_000));
    assert_eq!(state.simulated_skills[&1], (1, 250));
    let second = advance(&sde, &mut preview, 100, 10, false).unwrap();
    assert!(second.changes.is_empty());
    assert_eq!(second.return_skill_points, target + 250);
    assert!(preview.is_none());
    assert!(advance(&sde, &mut preview, 100, 10, true).is_err());
}
