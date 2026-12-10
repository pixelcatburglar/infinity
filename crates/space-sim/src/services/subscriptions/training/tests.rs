//! Deterministic player queue transitions through the shared subscription mutation.
use super::*;
use infinity_core::{consts::{CATEGORY_SKILL, FILETIME_MINUTE}, time::filetime_now};
use infinity_service::{identity::Identity, subscriptions::{ALPHA, OMEGA}};
use infinity_storage::dao::skills::{queue, training as trained};
use marshal::Value;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn grade_switch_banks_old_rate_retimes_and_preserves_paused_queue() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let (client, _peer) = crate::services::tests::client(db.clone(), fixture.character).await;
    let state = infinity_service::skills::clone_state(&db, fixture.character).await.unwrap();
    assert_eq!(state.effective_grade(filetime_now()), OMEGA);
    let skill = client.sde.types.iter().find(|skill| skill.category_id == Some(CATEGORY_SKILL)
        && client.sde.clone_grades.alpha_cap(state.race_id, skill.type_id) >= 1
        && infinity_social::skills::requirements::requirements(&client.sde, skill.type_id).next().is_none()).unwrap().type_id;
    trained::set_level(&db, fixture.character, skill, 0, 0).await.unwrap();
    let value = Value::Dict(vec![(Value::Int(0), Value::tuple([Value::Int(i64::from(skill)), Value::Int(1)]))]);
    crate::services::skills::training::save_queue(&Identity::from_session(&client.session), &db, &client.world, &client.sde, &value, true, true, |_| Ok(())).await.unwrap();
    let before = queue::list(&db, fixture.character).await.unwrap().remove(0);
    let at = before.start_time.unwrap() + FILETIME_MINUTE;
    assert!(at < before.end_time.unwrap());
    let expected = infinity_social::skills::training::points_at(before.start_sp, before.dest_sp, before.start_time.unwrap(), before.end_time.unwrap(), at);
    apply(&db, &client.world, fixture.account, at, Change::Grant { actor: fixture.account, grade: ALPHA, duration: None, grace_secs: 0 }).await.unwrap();
    let alpha = queue::list(&db, fixture.character).await.unwrap().remove(0);
    assert_eq!(alpha.start_sp, expected);
    assert_eq!(alpha.start_time, Some(at));
    let banked = trained::current(&db, fixture.character).await.unwrap().into_iter().find(|row| row.type_id == skill).unwrap();
    assert_eq!((banked.level, banked.skill_points), (0, expected));
    apply(&db, &client.world, fixture.account, at, Change::Grant { actor: fixture.account, grade: OMEGA, duration: None, grace_secs: 0 }).await.unwrap();
    let omega = queue::list(&db, fixture.character).await.unwrap().remove(0);
    assert_eq!(alpha.end_time.unwrap() - at, 2 * (omega.end_time.unwrap() - at));
    apply(&db, &client.world, fixture.account, at, Change::Grant { actor: fixture.account, grade: OMEGA, duration: Some(60), grace_secs: 0 }).await.unwrap();
    let finite = dao::by_user(&db, fixture.account).await.unwrap();
    let deadline = finite.grace_until.unwrap();
    let before_expiry = queue::list(&db, fixture.character).await.unwrap().remove(0);
    assert!(deadline < before_expiry.end_time.unwrap());
    let expected_expiry = infinity_social::skills::training::points_at(before_expiry.start_sp, before_expiry.dest_sp, before_expiry.start_time.unwrap(), before_expiry.end_time.unwrap(), deadline);
    apply(&db, &client.world, fixture.account, deadline, Change::Expire(deadlines::Payload { user: fixture.account, revision: finite.revision, deadline })).await.unwrap();
    let expired = queue::list(&db, fixture.character).await.unwrap().remove(0);
    assert_eq!((expired.start_sp, expired.start_time), (expected_expiry, Some(deadline)));
    assert_eq!(dao::by_user(&db, fixture.account).await.unwrap().grade, ALPHA);
    crate::services::skills::training::save_queue(&Identity::from_session(&client.session), &db, &client.world, &client.sde, &value, false, true, |_| Ok(())).await.unwrap();
    apply(&db, &client.world, fixture.account, deadline, Change::Grant { actor: fixture.account, grade: ALPHA, duration: None, grace_secs: 0 }).await.unwrap();
    let paused = queue::list(&db, fixture.character).await.unwrap();
    assert_eq!(paused.len(), 1);
    assert_eq!((paused[0].start_time, paused[0].end_time), (None, None));
    let retained = trained::current(&db, fixture.character).await.unwrap().into_iter().find(|row| row.type_id == skill).unwrap();
    assert_eq!((retained.level, retained.skill_points), (banked.level, expected_expiry));
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
}
