//! Real queue-save and pause scenario, shared unchanged by before/after measurements.
use super::super::*;
use crate::services::tests::{client, fixture};
use infinity_core::consts::{CATEGORY_SKILL, FILETIME_MINUTE};
use infinity_storage::dao::skills::{queue, training};

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn multi_level_save_pause_and_abort_preserve_progress_and_notifications() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    fixture::seed_skill(&db, f.character).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let skill = c.sde.types.iter().find(|row| row.category_id == Some(CATEGORY_SKILL)
        && infinity_social::skills::requirements::requirements(&c.sde, row.type_id).next().is_none()).unwrap().type_id;
    let now = filetime_now();
    db.execute("UPDATE game.skills SET type_id=$2 WHERE character_id=$1", &[&f.character, &skill]).await.unwrap();
    db.execute("UPDATE game.skill_queue SET type_id=$2, start_time=$3, end_time=$4 WHERE character_id=$1", &[&f.character, &skill, &(now - FILETIME_MINUTE), &(now + FILETIME_MINUTE)]).await.unwrap();
    let value = Value::Dict((0..3).map(|position| (Value::Int(position), Value::tuple([Value::Int(i64::from(skill)), Value::Int(position + 1)]))).collect());
    let identity = Identity::from_session(&c.session);
    let job = format!("{}:{}", infinity_social::skills::completion::KIND, f.character);
    let mut previous_sp = 0;
    for (phase, queue_value, activate, notify) in [("save", &value, true, true), ("pause", &value, false, true), ("abort", &Value::Dict(vec![]), false, false)] {
        let mut queue_notices = 0;
        let started = std::time::Instant::now();
        save_queue(&identity, &db, &c.world, &c.sde, queue_value, activate, notify, |notification| {
            if let Notification::Pilot { char_id, ref event, .. } = notification {
                if char_id == f.character && event == "OnNewSkillQueueSaved" { queue_notices += 1; }
            }
            online::dispatch_notification(notification, &c.world, &c.notify_tx, Some(f.character))
        }).await.unwrap();
        eprintln!("skill-queue-benchmark phase={phase} elapsed_us={}", started.elapsed().as_micros());
        let rows = queue::list(&db, f.character).await.unwrap();
        let points = training::current(&db, f.character).await.unwrap().into_iter().find(|row| row.type_id == skill).unwrap().skill_points;
        assert!(points >= 50 && points >= previous_sp);
        previous_sp = points;
        if phase == "abort" { assert!(rows.is_empty()); }
        else {
            assert_eq!(rows.len(), 3);
            assert_eq!(rows.iter().map(|row| row.to_level).collect::<Vec<_>>(), [1, 2, 3]);
            assert_eq!(rows[0].start_sp, points);
            if activate {
                assert!(rows.iter().all(|row| row.start_time.is_some() && row.end_time.is_some()));
                assert!(rows.windows(2).all(|pair| pair[0].end_time == pair[1].start_time));
            } else { assert!(rows.iter().all(|row| row.start_time.is_none() && row.end_time.is_none())); }
        }
        let due = db.query_opt("SELECT due_at FROM game.jobs WHERE job_id=$1", &[&job]).await.unwrap().map(|row| row.get::<_, i64>("due_at"));
        assert_eq!(due, rows.first().and_then(|row| row.end_time));
        assert_eq!(queue_notices, i32::from(notify));
    }
    fixture::cleanup(&db, f).await.unwrap();
}
