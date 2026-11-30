//! Pure skill business assertions without server runtime fixtures.
use super::*;
fn entry(position: i32, type_id: i32, start: Option<i64>, end: Option<i64>) -> queue::QueueEntry {
    queue::QueueEntry { position, type_id, to_level: 1, start_sp: 0, dest_sp: 100, start_time: start, end_time: end }
}

#[test]
fn removing_active_and_future_skills_preserves_other_queue_timing() {
    let rows = vec![entry(0, 1, Some(10), Some(30)), entry(1, 2, Some(30), Some(50)), entry(2, 3, Some(50), Some(80))];
    let kept = retain_queue(rows, &[1, 3].into_iter().collect(), 20);
    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].position, kept[0].type_id, kept[0].start_time, kept[0].end_time), (0, 2, Some(20), Some(40)));
}

#[test]
fn removing_paused_entry_preserves_unrelated_paused_entry() {
    let rows = vec![entry(0, 1, None, None), entry(1, 2, None, None)];
    let kept = retain_queue(rows, &[1].into_iter().collect(), 20);
    assert_eq!((kept[0].position, kept[0].type_id, kept[0].start_time), (0, 2, None));
}
