//! Regression for the live pilot queue budget consumed by Conduit publication.
use super::*;

#[test]
fn cohort_population_admission_preserves_keys_and_reserves_the_whole_group() {
    let pilots = Arc::new(Pilots { capacity: 3, ..Pilots::default() });
    let system = 1;
    assert!(pilots.request_entry(system, 10, 3).is_err());
    assert!(pilots.request_entry(system, 11, 3).is_err());
    pilots.pump_queue(system, 1);

    // Two existing queue keys do not authorize a third cohort member. The
    // refusal must not consume either earlier member's real entry key.
    assert!(Admission::reserve(pilots.clone(), system, vec![10, 11, 12], 1).is_err());
    {
        let queues = infinity_core::poison::lock_or_exit(pilots.queues.lock());
        let queue = &queues[&system];
        assert!(queue.keys.contains_key(&10) && queue.keys.contains_key(&11));
        assert!(queue.reserved.is_empty());
    }
    let admitted = Admission::reserve(pilots.clone(), system, vec![10, 11], 1).unwrap();
    assert!(pilots.request_entry(system, 20, 1).is_err(), "both arriving pilots count before installation");
    pilots.pump_queue(system, 1);
    {
        let queues = infinity_core::poison::lock_or_exit(pilots.queues.lock());
        let queue = &queues[&system];
        assert!(!queue.keys.contains_key(&20));
        assert_eq!(queue.reserved.len(), 2);
    }
    drop(admitted);
    // SQL refusal returns the entire budget and both keys, without losing the
    // unrelated waiting pilots or silently admitting one cohort member.
    let mut retry = Admission::reserve(pilots.clone(), system, vec![10, 11], 1).unwrap();
    retry.commit();
    drop(retry);
    assert!(pilots.request_entry(system, 10, 3).is_err(), "committed key is consumed once");
    let queues = infinity_core::poison::lock_or_exit(pilots.queues.lock());
    let queue = &queues[&system];
    assert!(queue.reserved.is_empty());
    assert!(queue.waiting.contains(&12) && queue.waiting.contains(&20));
}
