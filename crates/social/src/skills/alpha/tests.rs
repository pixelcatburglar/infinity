use super::*;
use infinity_service::subscriptions::{OMEGA, ALPHA};

fn data() -> infinity_sde::Sde {
    let mut sde = infinity_sde::testing::empty(b"", r#"{"arc_path_half_angle_proxy":15.0,"weapons":[{"type_id":1,"classification":"cylinder","mode":"point","guid_family":"SWDamageBeam"}]}"#);
    sde.clone_grades = infinity_sde::clone_grades::CloneGrades::from_rows(
        infinity_sde::clone_grades::ALPHA_RACES.into_iter().map(|race| format!(r#"{{"_key":{race},"skills":[{{"typeID":1,"level":3}}]}}"#)).collect(), |id| id == 1,
    ).unwrap();
    sde
}
fn state(grade: i16) -> CloneState { CloneState { race_id: 1, clone_grade: grade, grace_until: None } }
fn row(level: i32, start: i64, end: i64) -> QueueEntry {
    QueueEntry { position: 0, type_id: 1, to_level: level, start_sp: start, dest_sp: end, start_time: None, end_time: None }
}

#[test]
fn alpha_training_takes_twice_omega_time_and_grace_keeps_omega_rate() {
    let sde = data();
    let attrs: HashMap<_, _> = infinity_core::consts::dogma::CHAR_ATTRIBUTES.into_iter().map(|id| (id, 20.0)).collect();
    let mut omega = [row(1, 0, 1000)];
    super::super::training::schedule_queue(&sde, &mut omega, &attrs, Some(0)).unwrap();
    let mut alpha_attrs = attrs.clone();
    scale_attributes(&mut alpha_attrs, state(ALPHA), 0);
    let mut alpha = [row(1, 0, 1000)];
    super::super::training::schedule_queue(&sde, &mut alpha, &alpha_attrs, Some(0)).unwrap();
    assert_eq!(alpha[0].end_time, omega[0].end_time.map(|end| end * 2));
    let grace = CloneState { grace_until: Some(100), ..state(OMEGA) };
    let mut grace_attrs = attrs.clone();
    scale_attributes(&mut grace_attrs, grace, 99);
    assert_eq!(grace_attrs, attrs);
    scale_attributes(&mut grace_attrs, grace, 100);
    assert_eq!(grace_attrs, alpha_attrs);
}

#[test]
fn alpha_activation_checks_all_queued_levels_and_counts_each_skill_once() {
    let sde = data();
    let rows = [row(1, 0, 250), row(2, 250, 1415), row(3, 1415, 8000)];
    let current = [(1, 0), (2, ALPHA_MAX_TRAINING_SP - 8000)];
    assert!(validate(&sde, state(ALPHA), 0, &rows, current.into_iter()).is_ok());
    assert!(matches!(validate(&sde, state(ALPHA), 0, &rows, [(1, 0), (2, ALPHA_MAX_TRAINING_SP - 7999)].into_iter()), Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_SKILL_QUEUE_OVER_ALPHA_SP));
    assert!(matches!(validate(&sde, state(ALPHA), 0, &[row(4, 8000, 45255)], current.into_iter()), Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_SKILL_QUEUE_REQUIRES_OMEGA));
    assert!(validate(&sde, state(OMEGA), 0, &[row(5, 0, 256000)], [(1, ALPHA_MAX_TRAINING_SP)].into_iter()).is_ok());
    let mut skills = [Skill { type_id: 1, level: 0, skill_points: 0 }, Skill { type_id: 2, level: 5, skill_points: ALPHA_MAX_TRAINING_SP - 100 }];
    let mut queue = [row(1, 0, 250)];
    queue[0].start_time = Some(0);
    queue[0].end_time = Some(100);
    assert!(guard_head(&sde, state(ALPHA), 100, &mut skills, &mut queue));
    assert_eq!(skills[0].skill_points, 100);
    assert_eq!(skills[0].level, 0);
    assert_eq!(skills[1].skill_points, ALPHA_MAX_TRAINING_SP - 100);
    assert_eq!((queue[0].start_time, queue[0].end_time), (None, None));
    assert_eq!(queue[0].dest_sp, 250);
}
