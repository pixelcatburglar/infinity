use super::*;

fn slot(charges: Option<i32>) -> Slot {
    Slot { slot: 0, ability_id: 1, effect_id: 1, target_mode: "untargeted".into(), charges,
        rearm_seconds: None, cooldown_seconds: None, disallow_high_sec: false, disallow_low_sec: false,
        allow_in_force_field: None, turret_graphic_id: None, required_skill_ids: vec![], operand_attribute_ids: vec![] }
}

#[test]
fn mixed_member_resources_keep_individual_rounds_and_real_cooldown() {
    let limited = slot(Some(4));
    let spec = FighterType { type_id: 1, class_name: "LIGHT".into(), slots: vec![limited.clone()] };
    assert_eq!(pristine(&spec).unwrap(), [Some(MemberSlot { remaining: Some(4), cooldown: None }), None, None]);
    let poor = MemberSlot { remaining: Some(1), cooldown: Some(Cooldown { started_at: 4, ends_at: 12 }) };
    let rich = MemberSlot { remaining: Some(4), cooldown: Some(Cooldown { started_at: 7, ends_at: 20 }) };
    let projection = project_slot(&limited, [&poor, &rich].into_iter(), 10).unwrap();
    assert_eq!(projection, SlotProjection { remaining: Some(1), cooldown: rich.cooldown });
    assert_eq!(project_slot(&limited, [&rich].into_iter(), 10).unwrap().remaining, Some(4));
    assert_eq!(project_slot(&limited, [&poor, &rich].into_iter(), 20).unwrap().cooldown, None);
    assert_eq!(project_slot(&limited, [&MemberSlot { remaining: Some(0), cooldown: None }].into_iter(), 0).unwrap().remaining, Some(0));
    assert!(project_slot(&limited, [&MemberSlot { remaining: Some(5), cooldown: None }].into_iter(), 0).is_err());
    assert!(project_slot(&limited, [&MemberSlot { remaining: Some(1), cooldown: Some(Cooldown { started_at: 2, ends_at: 1 }) }].into_iter(), 0).is_err());
    assert!(project_slot(&limited, std::iter::empty(), 0).is_err());
    assert!(project_slot(&limited, [&MemberSlot { remaining: None, cooldown: None }].into_iter(), 0).is_err());
    let unlimited = slot(None);
    assert_eq!(project_slot(&unlimited, [&MemberSlot { remaining: None, cooldown: None }].into_iter(), 0).unwrap().remaining, None);
    assert!(project_slot(&unlimited, [&MemberSlot { remaining: Some(0), cooldown: None }].into_iter(), 0).is_err());
}

#[test]
fn successful_slot_expenditure_preserves_member_hp_and_other_slots() {
    use crate::space::combat::squadron::{Entry, EntrySource, Squadron};
    let mut finite = slot(Some(4));
    finite.cooldown_seconds = Some(5.0);
    let mut unlimited = slot(None);
    unlimited.slot = 1;
    let mut terminal = slot(Some(2));
    terminal.slot = 2;
    let spec = FighterType { type_id: 1, class_name: "LIGHT".into(), slots: vec![finite, unlimited, terminal] };
    let mut members = vec![
        crate::space::fighters::tests::member(0, 11, 1, 0, 0.5, 1.0, [1.0; 4]),
        crate::space::fighters::tests::member(1, 12, 1, 0, 2.0, 2.0, [1.0; 4]),
    ];
    for member in &mut members { member.slots = pristine(&spec).unwrap(); }
    members[0].slots[0].as_mut().unwrap().remaining = Some(1);
    let entry = Entry {
        control_epoch: 0, squadron_revision: 0, roster_generation: 1,
        fences: [Some((11, 0)), Some((12, 0)), Some((13, 0))], slots: spec.slots, source: EntrySource::Synthetic,
    };
    let mut incomplete = members.clone();
    incomplete[1].slots[0] = None;
    assert!(Squadron::new(entry.clone(), incomplete).is_none());
    let mut squadron = Squadron::new(entry, members).unwrap();
    let before = squadron.members().to_vec();
    let at = infinity_core::time::filetime_ticks_from_seconds(10);
    let declined = squadron.prepare_expend_slot(0, at).unwrap();
    assert_eq!(squadron.members(), before);
    drop(declined);
    assert_eq!(squadron.members(), before);
    let payment = squadron.prepare_expend_slot(0, at).unwrap();
    let spent = squadron.commit_expend_slot(payment);
    assert_eq!(spent.remaining, Some(0));
    assert_eq!(spent.cooldown, Some(Cooldown { started_at: at, ends_at: infinity_core::time::filetime_ticks_from_seconds(15) }));
    assert_eq!(squadron.members()[1].slots[0].unwrap().remaining, Some(3));
    for (member, original) in squadron.members().iter().zip(&before) {
        assert_eq!((member.shield, member.capacity, member.resonance), (original.shield, original.capacity, original.resonance));
        assert_eq!(member.slots[1..], original.slots[1..]);
    }
    let paid = squadron.members().to_vec();
    assert!(squadron.prepare_expend_slot(0, at).is_none());
    assert_eq!(squadron.members(), paid);
    let hit = squadron.plan_hit([0.5, 0.0, 0.0, 0.0], true).unwrap();
    assert!(squadron.apply_hit(&hit));
    let payment = squadron.prepare_expend_slot(2, at).unwrap();
    assert_eq!(squadron.commit_expend_slot(payment).remaining, Some(1));
    assert_eq!(squadron.members()[0].slots[2], before[0].slots[2]);
    assert_eq!(squadron.members()[1].slots[2].unwrap().remaining, Some(1));
}
