use super::*;
use crate::services::crimewatch::state;

#[test]
fn inheritance_extends_only_changed_slots_and_keeps_them_on_repeat() {
    crate::tests::init_config();
    let (helper, recipient) = (-201, -202);
    let now = infinity_core::time::filetime_now();
    {
        let mut st = state();
        let recipient_pilot = st.pilots.entry(recipient).or_default();
        recipient_pilot.weapons_until = now + 1_000_000;
        recipient_pilot.pvp_until = now + 2_000_000;
        recipient_pilot.npc_until = 0;
        recipient_pilot.criminal_until = 0;
        recipient_pilot.suspect_until = 0;
        st.pilots.entry(helper).or_default().pvp_until = now + 3_000_000;
    }
    let plan = ConsequencePlan::inherit(helper, recipient, now);
    assert_eq!(plan.helper(), helper);
    let system = System::default();
    let _ = plan.apply_in_actor(&system);
    {
        let st = state();
        let pilot = st.pilots.get(&helper).unwrap();
        assert_eq!(pilot.weapons_until, now + 1_000_000);
        assert_eq!(pilot.pvp_until, now + 3_000_000);
        assert_eq!((pilot.npc_until, pilot.criminal_until, pilot.suspect_until), (0, 0, 0));
    }
    // A repeated accepted assistance keeps the same absolute deadlines.
    let before = state().pilots.get(&helper).unwrap().weapons_until;
    let _ = plan.apply_in_actor(&system);
    assert_eq!(state().pilots.get(&helper).unwrap().weapons_until, before);
    state().pilots.remove(&helper);
    state().pilots.remove(&recipient);
}

#[test]
fn inherited_suspect_is_the_recipients_remaining_deadline() {
    crate::tests::init_config();
    let (helper, recipient) = (-203, -204);
    let now = infinity_core::time::filetime_now();
    let suspect = now + 5_000_000;
    state().pilots.entry(recipient).or_default().suspect_until = suspect;
    let plan = ConsequencePlan::inherit(helper, recipient, now);
    let system = System::default();
    let _ = plan.apply_in_actor(&system);
    assert_eq!(state().pilots.get(&helper).unwrap().suspect_until, suspect);
    let natural = crate::services::crimewatch::timers::natural_deadline(crate::services::crimewatch::control::TimerKind::Suspect, now);
    assert!(suspect - now < natural - now);
    state().pilots.remove(&helper);
    state().pilots.remove(&recipient);
}
