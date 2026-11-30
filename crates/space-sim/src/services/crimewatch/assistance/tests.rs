use super::{assistance_assessment, assistance_required, required_for_admission, selected_union};
use crate::services::crimewatch::{control::SafetyLevel, safety, safety::Consequence, state};
use std::sync::Arc;

#[test]
fn aid_matrix_uses_the_targets_current_flags_and_the_self_rule() {
    crate::tests::init_config();
    let (helper, target) = (-211, -212);
    let now = infinity_core::time::filetime_now();
    let pair = |owner, target| {
        let assessment = assistance_assessment(owner, target, now);
        (assessment.required, assessment.consequence)
    };
    assert!(pair(helper, helper) == (SafetyLevel::Full, Consequence::None));
    assert!(pair(helper, target) == (SafetyLevel::Full, Consequence::None));
    state().pilots.entry(target).or_default().suspect_until = now + 1_000;
    assert!(pair(helper, target) == (SafetyLevel::Partial, Consequence::Suspect));
    state().pilots.get_mut(&target).unwrap().criminal_until = now + 1_000;
    assert!(pair(helper, target) == (SafetyLevel::None, Consequence::Criminal));
    state().pilots.remove(&target);
}

#[test]
fn nonempire_aid_requires_full_even_for_a_flagged_recipient() {
    crate::tests::init_config();
    let (helper, target) = (-213, -214);
    let now = infinity_core::time::filetime_now();
    state().pilots.entry(target).or_default().criminal_until = now + 1_000;
    assert!(assistance_required(false, helper, target, now).required == SafetyLevel::Full);
    assert!(assistance_required(true, helper, target, now).required == SafetyLevel::None);
    state().pilots.remove(&target);
}

#[test]
fn preference_only_rejects_a_stricter_setting() {
    assert!(safety::check(SafetyLevel::Full, SafetyLevel::None).is_err());
    assert!(safety::check(SafetyLevel::Full, SafetyLevel::Partial).is_err());
    assert!(safety::check(SafetyLevel::None, SafetyLevel::Full).is_ok());
    assert!(safety::check(SafetyLevel::Partial, SafetyLevel::Partial).is_ok());
    assert!(safety::check(SafetyLevel::Full, SafetyLevel::Full).is_ok());
}

#[test]
fn an_unpublished_preference_refuses_the_frozen_union() {
    let character = i64::MIN;
    let selected = [(1, Some(2), Some(3), true)];
    assert!(selected_union(&crate::space::System::default(), character, 0, &selected).is_err());
    assert!(safety::current(character).is_err());
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn admission_law_uses_region_and_packed_range_metadata() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let world = crate::space::World::new(db.clone(), sde.clone(), 0);
    // One real offensive effect that also carries the client's missing-target
    // range attribute, and two real systems on either side of the boundary.
    let effect = sde.types.iter().flat_map(|ty| ty.effects()).find_map(|row| {
        let effect = sde.dogma.effect(row.effect_id)?;
        (effect.is_offensive && effect.range_attribute_id.is_some()).then_some(row.effect_id)
    }).expect("offensive range effect");
    let threshold = infinity_config::game().crimewatch.highsec_threshold;
    let highsec = sde.map.systems().find(|s| s.security.is_some_and(|x| x >= threshold)).unwrap().solar_system_id;
    let lowsec = sde.map.systems().find(|s| s.security.is_some_and(|x| x <= 0.0)).unwrap().solar_system_id;
    world.system(highsec).await.unwrap();
    world.system(lowsec).await.unwrap();
    let effect = i64::from(effect);
    let in_system = |system: i64, target: Option<i64>, illegal: bool| {
        world.with(system, move |s| required_for_admission(s, -1, target, effect, illegal))
    };
    // Lawful high-sec needs Full; an illegal targeted hit needs None there.
    assert!(in_system(highsec, Some(1), false).await.unwrap() == Ok(Some(SafetyLevel::Full)));
    assert!(in_system(highsec, Some(1), true).await.unwrap() == Ok(Some(SafetyLevel::None)));
    // Null-sec universal legality is the Full requirement for a new action.
    assert!(in_system(lowsec, Some(1), true).await.unwrap() == Ok(Some(SafetyLevel::Full)));
    // A missing-target range launch in empire is admitted only by None; the
    // same launch outside empire keeps the universal proof.
    assert!(in_system(highsec, None, false).await.unwrap() == Ok(Some(SafetyLevel::None)));
    assert!(in_system(lowsec, None, false).await.unwrap() == Ok(Some(SafetyLevel::Full)));
    drop(world);
}
