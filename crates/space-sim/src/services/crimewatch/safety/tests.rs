use super::*;
use crate::services::crimewatch::control::SafetyLevel;

#[test]
fn preference_rejects_only_when_stricter() {
    assert!(check(SafetyLevel::Full, SafetyLevel::None).is_err());
    assert!(check(SafetyLevel::Full, SafetyLevel::Partial).is_err());
    assert!(check(SafetyLevel::Partial, SafetyLevel::None).is_err());
    assert!(check(SafetyLevel::None, SafetyLevel::Full).is_ok());
    assert!(check(SafetyLevel::Partial, SafetyLevel::Partial).is_ok());
    assert!(check(SafetyLevel::Full, SafetyLevel::Full).is_ok());
}

#[test]
fn unpublished_preference_is_unavailable() {
    assert!(current(i64::MIN).is_err());
}

#[test]
fn a_stale_older_publication_never_replaces_a_newer_one() {
    crate::tests::init_config();
    let character = -301;
    publish_level(character, 2, SafetyLevel::Full);
    publish_level(character, 1, SafetyLevel::None);
    assert!(current(character) == Ok(SafetyLevel::Full));
    publish_level(character, 2, SafetyLevel::Partial);
    assert!(current(character) == Ok(SafetyLevel::Partial));
    state().pilots.remove(&character);
}

#[test]
fn an_abandoned_owner_seals_and_releases_its_marker() {
    crate::tests::init_config();
    let character = -302;
    let token = begin(character).expect("owner token");
    publish_level(character, token, SafetyLevel::Partial);
    drop(Owner { character, token, done: false });
    assert!(current(character).is_err());
    assert!(state().pilots.get(&character).unwrap().safety_unavailable);
    assert_eq!(state().pilots.get(&character).unwrap().safety_pending, None);
    state().pilots.remove(&character);
}

#[test]
fn an_exhausted_token_identity_seals_instead_of_reusing() {
    crate::tests::init_config();
    let character = -303;
    state().pilots.entry(character).or_default().safety_next = u64::MAX;
    assert!(begin(character).is_none());
    assert!(state().pilots.get(&character).unwrap().safety_unavailable);
    assert!(current(character).is_err());
    state().pilots.remove(&character);
}

#[test]
fn a_confirmed_publication_clears_the_unavailable_marker() {
    crate::tests::init_config();
    let character = -304;
    publish_unavailable(character, 0);
    assert!(current(character).is_err());
    publish_level(character, 1, SafetyLevel::Partial);
    assert!(current(character) == Ok(SafetyLevel::Partial));
    state().pilots.remove(&character);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn cancelled_waiter_does_not_cancel_owned_setter() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let world = crate::space::World::new(db.clone(), crate::tests::shared_sde(&db).await, 1);
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    committed(commit(db.clone(), world.clone(), fixture.character, SafetyLevel::Full)).await.unwrap();
    let gate = gate(fixture.character);
    let held = gate.lock().await;
    drop(commit(db.clone(), world.clone(), fixture.character, SafetyLevel::None));
    drop(held);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while current(fixture.character) != Ok(SafetyLevel::None) { tokio::task::yield_now().await; }
    }).await.expect("owned setter did not publish after cancellation");
    assert_eq!(infinity_storage::dao::characters::crimewatch::safety(&db, fixture.character).await.unwrap(), Some(0));
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn failed_fenced_proof_leaves_safety_unavailable() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let world = crate::space::World::new(db.clone(), crate::tests::shared_sde(&db).await, 1);
    committed(commit(db.clone(), world.clone(), fixture.character, SafetyLevel::Full)).await.unwrap();
    db.execute("UPDATE game.characters SET deleted=true WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        assert!(committed(commit(db.clone(), world.clone(), fixture.character, SafetyLevel::None)).await.is_err());
        assert!(matches!(current(fixture.character), Err(crate::space::combat_facts::Refusal::SafetyUnavailable)));
        assert!(prime(&db, fixture.character).await.is_err());
        assert!(matches!(current(fixture.character), Err(crate::space::combat_facts::Refusal::SafetyUnavailable)));
    }).await;
    db.execute("UPDATE game.characters SET deleted=false WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn concurrent_setters_leave_durable_and_published_levels_equal() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let world = crate::space::World::new(db.clone(), crate::tests::shared_sde(&db).await, 1);
    let a = commit(db.clone(), world.clone(), fixture.character, SafetyLevel::None);
    let b = commit(db.clone(), world.clone(), fixture.character, SafetyLevel::Partial);
    let (a, b) = tokio::join!(committed(a), committed(b));
    assert!(a.unwrap() == SafetyLevel::None);
    assert!(b.unwrap() == SafetyLevel::Partial);
    let level = current(fixture.character).unwrap();
    assert!(level == SafetyLevel::None || level == SafetyLevel::Partial);
    assert_eq!(infinity_storage::dao::characters::crimewatch::safety(&db, fixture.character).await.unwrap(), Some(level as i64));
    assert!(state().pilots.get(&fixture.character).unwrap().safety_pending.is_none());
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
}
