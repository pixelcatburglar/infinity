//! Pure skill business assertions without server runtime fixtures.
use super::*;
#[test]
fn projected_points_include_only_clamped_active_progress() {
    let skill = Skill { type_id: 1, level: 1, skill_points: 100 };
    let row = QueueEntry { position: 0, type_id: 1, to_level: 2, start_sp: 100, dest_sp: 200, start_time: Some(10), end_time: Some(20) };
    let mut plan = AdvancePlan { char_id: 1, through: 15, initial_skills: vec![skill.clone()], initial_queue: vec![row.clone()], initial_brain: vec![], initial_installations: vec![], skills: vec![skill], queue: vec![row], events: vec![], training_starts: vec![], queue_changed: false, brain_changed: false, boosters_changed: false };
    assert_eq!(plan.trained_points().unwrap_or_else(|_| panic!("projecting points")), 150);
    assert_eq!(plan.skills[0].skill_points, 100);
    plan.through = 30;
    assert_eq!(plan.trained_points().unwrap_or_else(|_| panic!("projecting capped points")), 200);
    plan.queue[0].end_time = None;
    assert_eq!(plan.trained_points().unwrap_or_else(|_| panic!("projecting inactive queue")), 100);
}

#[test]
fn interpolation_handles_extreme_timestamps() {
    assert_eq!(training::points_at(0, 100, i64::MIN, i64::MAX, i64::MIN), 0);
    assert_eq!(training::points_at(0, 100, i64::MIN, i64::MAX, i64::MAX), 100);
    assert_eq!(training::points_at(0, 100, 10, 20, 25), 100);
}
