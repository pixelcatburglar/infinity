//! Completion event ordering and duplicate suppression for skill training.
use infinity_core::time::{filetime_now};
use super::*;
use infinity_core::consts::CATEGORY_SKILL;
use infinity_storage::dao::skills::{queue as queue_dao, training as training_dao};

mod atomicity;
mod benchmark;



#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn queue_replacement_and_abort_bank_progress_and_update_deadline() {
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    fixture::seed_skill(&db, f.character).await.unwrap();
    let now = filetime_now();
    db.execute("UPDATE game.skill_queue SET start_time=$2, end_time=$3 WHERE character_id=$1", &[&f.character, &(now - infinity_core::consts::FILETIME_MINUTE), &(now + infinity_core::consts::FILETIME_MINUTE)]).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let type_id = c.sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SKILL) && infinity_social::skills::requirements::requirements(&c.sde, t.type_id).next().is_none()).expect("SDE must contain a skill without prerequisites").type_id;
    db.execute("UPDATE game.skills SET type_id=$2 WHERE character_id=$1", &[&f.character, &type_id]).await.unwrap();
    db.execute("UPDATE game.skill_queue SET type_id=$2 WHERE character_id=$1", &[&f.character, &type_id]).await.unwrap();
    let replacement = Value::Dict(vec![(Value::Int(0), Value::tuple([Value::Int(i64::from(type_id)), Value::Int(1)]))]);
    save_queue(&Identity::from_session(&c.session), &c.db, &c.world, &c.sde, &replacement, true, true, |n| online::dispatch_notification(n, &c.world, &c.notify_tx, c.session.int("charid"))).await.unwrap_or_else(|_| panic!("failed to replace skill queue"));
    let skills = training_dao::current(&db, f.character).await.unwrap();
    assert!(skills[0].skill_points >= 50);
    let id = format!("{}:{}", infinity_social::skills::completion::KIND, f.character);
    let row = db.query_one("SELECT due_at FROM game.jobs WHERE job_id=$1", &[&id]).await.unwrap();
    let queued = queue_dao::active(&db, f.character).await.unwrap().unwrap();
    assert_eq!(Some(row.get::<_, i64>("due_at")), queued.end_time);
    save_queue(&Identity::from_session(&c.session), &c.db, &c.world, &c.sde, &Value::Dict(vec![]), false, false, |n| online::dispatch_notification(n, &c.world, &c.notify_tx, c.session.int("charid"))).await.unwrap_or_else(|_| panic!("failed to abort skill queue"));
    assert!(queue_dao::list(&db, f.character).await.unwrap().is_empty());
    assert!(db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&id]).await.unwrap().is_none());
    assert!(training_dao::current(&db, f.character).await.unwrap()[0].skill_points >= 50);
    fixture::cleanup(&db, f).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn queue_save_completion_notifies_once_and_rollback_dispatches_nothing() {
    use crate::db::outbox::{Effect, Notification};
    use crate::lua::events::GameEvent;
    use crate::services::tests::{client, fixture};
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let _market = infinity_economy::market::lock().await;
    for notify in [true, false] {
        let f = fixture::create(&db).await.unwrap();
        fixture::seed_skill(&db, f.character).await.unwrap();
        let before = fixture::skill_fingerprint(&db, f.character).await.unwrap();
        let (c, _peer) = client(db.clone(), f.character).await;
        let sde = c.sde.clone();
        let fences = online::capture_online_fences(&c.world, &[f.character]).await;
        let dispatched = Arc::new(AtomicBool::new(false));
        let flag = dispatched.clone();
        let result: Result<(), CallError> = db.transaction(|tx, outbox: &mut Outbox<crate::services::effects::online::OnlineChanged>| {
            let sde = sde.clone();
            let fences = fences.clone();
            Box::pin(async move {
                save_queue_tx(tx, outbox, &sde, &fences, f.character, vec![], false, notify, filetime_now(), Default::default(), &[]).await?;
                Err(CallError::Internal(anyhow::anyhow!("force rollback")))
            })
        }, |(), _outbox| async move {
            flag.store(true, Ordering::SeqCst);
            Ok(())
        }).await;
        assert!(result.is_err());
        assert!(!dispatched.load(Ordering::SeqCst));
        assert_eq!(fixture::skill_fingerprint(&db, f.character).await.unwrap(), before);
        assert!(infinity_storage::dao::skills::history::list(&db, f.character, 50).await.unwrap().is_empty());

        let effects = db.transaction(|tx, outbox: &mut Outbox<crate::services::effects::online::OnlineChanged>| {
            let sde = sde.clone();
            let fences = fences.clone();
            Box::pin(async move {
                save_queue_tx(tx, outbox, &sde, &fences, f.character, vec![], false, notify, filetime_now(), Default::default(), &[]).await?;
                Ok(())
            })
        }, |(), outbox| async move { Ok::<_, CallError>({ let entries = outbox.into_entries(); let owners: Vec<i64> = entries.iter().filter_map(|effect| match effect { crate::db::outbox::Effect::Operation(crate::services::effects::online::OnlineChanged::Character { owner, .. }) => Some(*owner), crate::db::outbox::Effect::Operation(_) => panic!("unexpected online reconciliation operation"), _ => None }).collect(); assert_eq!(owners, [f.character]); entries }) }).await.unwrap_or_else(|_| panic!("failed to save skill queue and collect effects"));
        let mut changed = 0;
        let trained = crate::db::outbox::tests::events(&db, "SkillTrained", f.character).await.into_iter().filter(|event| matches!(event, GameEvent::SkillTrained { char_id, type_id: 1, level: 1 } if *char_id == f.character)).count();
        let mut brains = 0;
        let mut queues = 0;
        for effect in effects {
            match effect {
                Effect::Notification(Notification::Pilot { char_id, event, .. }) if char_id == f.character => {
                    if event == "OnServerSkillsChanged" { changed += 1; }
                    if event == crate::client::BRAIN_REFRESH { brains += 1; }
                    if event == "OnNewSkillQueueSaved" { queues += 1; }
                }
                _ => {}
            }
        }
        assert_eq!((changed, trained, brains, queues), (1, 1, 1, 1));
        fixture::cleanup(&db, f).await.unwrap();
    }
}
