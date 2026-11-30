//! Fleet projection excludes seats reserved for reconnect.
use super::*;

#[test]
fn points_follow_live_fleet_membership() {
    let mut st = State::default();
    let mut fleet = Fleet::new(1, Vec::new());
    fleet.members.insert(1, Member::new(NONE_ID, NONE_ID, ROLE_LEADER, JOB_CREATOR, 0));
    fleet.members.insert(2, Member::new(NONE_ID, NONE_ID, ROLE_MEMBER, JOB_NONE, 0));
    st.fleets.insert(10, fleet);
    st.of.insert(1, 10);
    st.of.insert(2, 10);
    st.recloners.insert((30, 40), Point { pilot: 2, system: 50, generation: Arc::new(AtomicBool::new(false)) });
    assert_eq!(points(&st, 10).items().unwrap().len(), 1);
    st.fleets.get_mut(&10).unwrap().members.get_mut(&2).unwrap().reconnect = Some(ReconnectState {
        generation: 1, deadline: Instant::now(), offered_session: None,
    });
    assert_eq!(points(&st, 10).items().unwrap().len(), 0);
}
