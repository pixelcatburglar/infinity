//! Synthetic licence admission and prerequisite-grant ordering checks.
use super::*;
use crate::rows::skill_plans::SkillPlanRow;

fn plans(edges: &[(i32, &str)]) -> SkillPlans {
    SkillPlans::from_rows(vec![], edges.iter().map(|&(id, data)| SkillPlanRow {
        key: Some(id.to_string()), data: data.into(),
    }).collect(), vec![], |_| true).unwrap()
}
fn row() -> String {
    r#"{"_key":1,"typeID":100,"skillLevels":[{"skillID":20,"level":2},{"skillID":10,"level":1},{"skillID":20,"level":4}]}"#.into()
}

#[test]
fn explicit_order_and_maximum_transitive_requirements() {
    let plans = plans(&[
        (20, r#"{"_key":20,"30":2,"10":3}"#),
        (10, r#"{"_key":10,"30":4,"5":1}"#),
    ]);
    let licences = RapidLicences::from_rows(vec![row()], |id| id == 100, |_| true, &plans).unwrap();
    let licence = licences.get(100).unwrap();
    assert_eq!(licence.targets, [(20, 4), (10, 1)]);
    assert_eq!(licence.closure, [(20, 4), (10, 3), (5, 1), (30, 4)]);
    assert!(licences.get(1).is_none());
    let unpublished = RapidLicences::from_rows(vec![row()], |_| false, |_| false, &plans).unwrap();
    assert!(unpublished.get(100).is_none());
}

#[test]
fn published_licence_refuses_invalid_or_cyclic_closure() {
    let missing = plans(&[(20, r#"{"_key":20,"30":2}"#)]);
    assert!(RapidLicences::from_rows(vec![row()], |_| true, |id| id != 30, &missing).is_err());
    let cyclic = plans(&[
        (20, r#"{"_key":20,"30":2}"#),
        (30, r#"{"_key":30,"20":1}"#),
    ]);
    assert!(RapidLicences::from_rows(vec![row()], |_| true, |_| true, &cyclic).is_err());
    let invalid = plans(&[(20, r#"{"_key":20,"30":0}"#)]);
    assert!(RapidLicences::from_rows(vec![row()], |_| true, |_| true, &invalid).is_err());
}
