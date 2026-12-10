//! Synthetic native Alpha family parsing and zero-cap semantics.
use super::*;

fn rows() -> Vec<String> {
    ALPHA_RACES.into_iter().map(|race|
        format!(r#"{{"_key":{race},"skills":[{{"typeID":10,"level":3}}]}}"#)).collect()
}

#[test]
fn native_families_and_absent_caps() {
    let grades = CloneGrades::from_rows(rows(), |id| id == 10).unwrap();
    for race in ALPHA_RACES {
        assert_eq!(grades.alpha_cap(race, 10), 3);
        assert_eq!(grades.alpha_cap(race, 11), 0);
    }
    assert_eq!(grades.alpha_cap(0, 10), 0);
    assert!(CloneGrades::from_rows(rows(), |_| false).is_err());
    let mut missing = rows();
    missing.pop();
    assert!(CloneGrades::from_rows(missing, |_| true).is_err());
}
