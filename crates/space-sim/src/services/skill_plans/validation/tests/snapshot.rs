//! Observe milestone arithmetic through canonical reconciliation and actual persisted rows.
use std::collections::BTreeMap;
use infinity_storage::dao::skills::{plans, plan_milestones, plan_progress, queue, training};

pub(super) async fn snapshot(db: &crate::db::Db, sde: &infinity_sde::Sde, milestone: plan_milestones::Milestone, trained: &BTreeMap<i32, training::Skill>, queued: &BTreeMap<i32, i32>) -> plan_progress::Snapshot {
    snapshot_with_queue(db, sde, milestone, trained, queued, None).await
}

pub(super) async fn snapshot_with_queue(db: &crate::db::Db, sde: &infinity_sde::Sde, milestone: plan_milestones::Milestone, trained: &BTreeMap<i32, training::Skill>, queued: &BTreeMap<i32, i32>, active: Option<queue::QueueEntry>) -> plan_progress::Snapshot {
    let owner = crate::services::tests::fixture::create(db).await.unwrap();
    let config = crate::tests::database::test_database();
    let (client, connection) = tokio_postgres::connect(&config.url, tokio_postgres::NoTls).await.unwrap();
    let mut wrapper = deadpool_postgres::ClientWrapper::new(client, tokio::spawn(async move { connection.await.unwrap(); }));
    let tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    let plan = [crate::handshake::random_u64().to_be_bytes(), crate::handshake::random_u64().to_be_bytes()].concat();
    let id = [crate::handshake::random_u64().to_be_bytes(), crate::handshake::random_u64().to_be_bytes()].concat();
    plans::create(&tx, &plan, plans::Owner::Character(owner.character), "snapshot", "", &[], &[], None).await.unwrap();
    plan_milestones::create(&tx, &id, &plan, &milestone.kind, milestone.type_id, milestone.level).await.unwrap();
    tx.execute("DELETE FROM game.skills WHERE character_id=$1", &[&owner.character]).await.unwrap();
    tx.execute("DELETE FROM game.skill_queue WHERE character_id=$1", &[&owner.character]).await.unwrap();
    for skill in trained.values() {
        training::starting_skill(&tx, owner.character, skill.type_id, skill.level, skill.skill_points).await.unwrap();
    }
    for (position, (&type_id, &level)) in queued.iter().enumerate() {
        let rank = infinity_social::skills::training::skill_type(sde, type_id).rank;
        let row = active.as_ref().filter(|row| row.type_id == type_id).cloned().unwrap_or_else(|| queue::QueueEntry { position: position as i32, type_id, to_level: level, start_sp: 0, dest_sp: infinity_social::skills::formulas::sp_for_level(rank, i64::from(level)), start_time: None, end_time: None });
        queue::insert_many(&tx, owner.character, std::slice::from_ref(&row)).await.unwrap();
    }
    infinity_social::skill_plans::progress::reconcile_tx(&tx, sde, owner.character, Some(&plan)).await.unwrap();
    let row = tx.query_one("SELECT required_sp,trained_sp,queued_sp,completed,valid FROM game.skill_plan_milestone_progress WHERE character_id=$1 AND milestone_id=$2", &[&owner.character, &id]).await.unwrap();
    let snapshot = plan_progress::Snapshot { milestone_id: id, required_sp: row.get("required_sp"), trained_sp: row.get("trained_sp"), queued_sp: row.get("queued_sp"), completed: row.get("completed"), valid: row.get("valid") };
    tx.rollback().await.unwrap();
    crate::services::tests::fixture::cleanup(db, owner).await.unwrap();
    snapshot
}
