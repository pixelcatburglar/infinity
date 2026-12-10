use super::*;

#[test]
fn next_mission_projection_preserves_order_and_derives_arc_start() {
    let first = ArcStep::from_parts(1, 10, Some(30), 20, "[ 3, invalid, 2, 3 ]", Some(4));
    assert_eq!(first.next, vec![3, 2, 3]);
    assert_eq!(first.fail, Some(4));
    assert_eq!(first.faction_id, Some(30));
    let steps = vec![first, ArcStep::from_parts(2, 10, Some(30), 20, "[]", None), ArcStep::from_parts(3, 10, None, 20, "[]", None)];
    let missions = Missions::from_rows(Vec::new(), Vec::new(), steps);
    assert!(missions.step(1).unwrap().start);
    assert!(!missions.step(2).unwrap().start);
    assert!(!missions.step(3).unwrap().start);
    assert_eq!(missions.step(2).unwrap().faction_id, Some(30));
    assert_eq!(missions.step(3).unwrap().faction_id, None);
}
