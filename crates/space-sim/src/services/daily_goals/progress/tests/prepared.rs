//! Real-host receipt replay, stale snapshots, cascades and fractional HP.
use std::sync::Arc;
use crate::{dao::progress::{self as journal, JournalEvent}, db::outbox::{Outbox, SourceKey}, lua::events::{GameEvent}, progress::{self, ApplyOutcome, ClaimMode, ContentProgressResources, DeliveryKey, PrepareOutcome}}; use infinity_service::facts::{FactContext, FactOrigin};

async fn apply_paid(resources: &crate::services::daily_goals::Resources, user: i64, owner: i64, id: &str, at: i64) {
    let batch = match super::super::payment::prepare(resources, user, owner, id, at).await {
        Ok(batch) => Arc::new(batch),
        Err(_) => panic!("real retained paid planner must prepare"),
    };
    resources.db.transaction::<_, _, crate::progress::ApplyError, Outbox, _, _, _>(|tx, outbox| {
        let batch = Arc::clone(&batch);
        Box::pin(async move {
            batch.prelock(tx).await?;
            let change = batch.paid().expect("unfinished retained goal has a paid plan");
            change.prelock(tx).await?;
            change.apply(tx, outbox).await
        })
    }, |(), outbox| std::future::ready(crate::db::outbox::dispatch_world((), outbox, &resources.world).map_err(crate::progress::ApplyError::from))).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock; run this exact test in its own process"]
async fn real_prepared_receipts_preserve_cascades_and_replay() {
    const CHILD: &str = "INFINITY_DAILY_PREPARED_NO_EFFECT_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "services::daily_goals::progress::tests::prepared::real_prepared_receipts_preserve_cascades_and_replay", "--ignored", "--nocapture"])
            .env(CHILD, "1").status().unwrap();
        assert!(status.success());
        return;
    }
    crate::tests::init_config();
    let registration = super::super::registration();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let registry = progress::tests::fixture_registry(&db, progress::Registry::new(vec![], vec![registration]).unwrap()).await;
    let db = db.with_progress_registry(registry);
    let (consumers, kinds) = db.progress_registry().subscription_arrays();
    let sde = Arc::new(crate::sde::load(&db).await.expect("real SDE required"));
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    let hub = crate::chat::Hub::new("test", db.clone(), world.clone());
    let nonce = crate::handshake::random_u64();
    let version = format!("prepared-test-{nonce}");
    let root = std::env::temp_dir().join(format!("daily-prepared-{nonce}"));
    std::fs::create_dir_all(root.join("content/daily_goals/data")).unwrap();
    let script = include_str!("../../../../../lua/daily_goals.lua").replace("content_version = \"2\"", &format!("content_version = \"{version}\""));
    let data = include_str!("../../../../../lua/content/daily_goals/data/daily_goals.json")
        .replacen("\"version\": \"2\"", &format!("\"version\": \"{version}\""), 1)
        .replace("[\"npc\",\"damage\",\"loyalty\"]", "[\"damage\"]")
        .replace("[\"scan\",\"jump\"]", "[\"jump\"]")
        .replace("\"key\":\"jump\",\"target\":5", "\"key\":\"jump\",\"target\":1")
        .replace("\"key\":\"bonus\",\"target\":2", "\"key\":\"bonus\",\"target\":1");
    std::fs::write(root.join("daily_goals.lua"), script).unwrap();
    std::fs::write(root.join("content/daily_goals/policy.lua"), include_bytes!("../../../../../lua/content/daily_goals/policy.lua")).unwrap();
    std::fs::write(root.join("content/daily_goals/data/daily_goals.json"), data).unwrap();
    crate::services::tests::fixture::install_required_killmark_content(&root);
    let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    config.lua.enabled = true;
    config.lua.scripts_dir = root.to_string_lossy().into_owned();
    crate::lua::initialize_content(&config.lua, &db, &sde).await.unwrap();
    crate::lua::start(&config, &db, &sde, &world, &hub).await.expect("real daily host required");
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let now = infinity_core::time::filetime_now();
    let wreck = i64::try_from(nonce & i64::MAX as u64).unwrap().max(1);
    let context = FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: None, station_id: None, origin: FactOrigin::Gm };
    let event = GameEvent::WreckSalvaged { char_id: fixture.character, wreck_id: wreck, wreck_type: 1, occurred_at: now, context };
    let row = JournalEvent { source_namespace: "business".into(), source_key: format!("WreckSalvaged:{wreck}"), schema_version: progress::codec::SCHEMA_VERSION, kind: event.kind().into(), occurred_at: now, recorded_at: now, payload: progress::codec::encode(&event).unwrap(), context: serde_json::to_string(&context).unwrap(), origin: context.origin.as_str().into(), ordinal: 0, subject_character_id: Some(fixture.character) };
    let inserted = journal::insert_batch(&db, &[row], consumers, kinds).await.unwrap();
    assert!(inserted[0].2);
    let key = DeliveryKey { consumer_key: registration.consumer_key.into(), event_id: inserted[0].1.clone() };
    let resources = ContentProgressResources { db: db.clone(), sde: sde.clone(), world: world.clone(), policies: crate::lua::retained_policies().unwrap() };
    let plan = match super::super::prepare::delivery(resources.clone(), key.clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("new receipt already applied") };
    let (client, connection) = tokio_postgres::connect(&crate::tests::database::test_database().url, tokio_postgres::NoTls).await.unwrap();
    let mut wrapper = deadpool_postgres::ClientWrapper::new(client, tokio::spawn(async move { connection.await.unwrap(); }));
    let tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    let mut outbox = Outbox::default();
    assert!(matches!(progress::apply_once_tx(&tx, &mut outbox, &sde, &registration, key.clone(), Some(plan.as_ref()), ClaimMode::Blocking).await.unwrap(), ApplyOutcome::Applied));
    tx.commit().await.unwrap();
    assert!(matches!(super::super::prepare::delivery(resources.clone(), key).await.unwrap(), PrepareOutcome::AlreadyApplied));
    let count: i64 = db.query_one("SELECT count(*) AS count FROM game.daily_goal_instances WHERE character_id=$1", &[&fixture.character]).await.unwrap().get("count");
    assert_eq!(count, 0);
    let occurrence = infinity_storage::dao::daily_goals::periods::bounds(&db, now).await.unwrap().month_end + 1;
    let jump = GameEvent::Jumped { char_id: fixture.character, ship_id: 2, from_system_id: 3, to_system_id: 4 };
    let row = JournalEvent { source_namespace: "business".into(), source_key: format!("Jumped:{wreck}"), schema_version: progress::codec::SCHEMA_VERSION, kind: jump.kind().into(), occurred_at: occurrence, recorded_at: now, payload: progress::codec::encode(&jump).unwrap(), context: "{}".into(), origin: "server".into(), ordinal: 0, subject_character_id: Some(fixture.character) };
    let inserted = journal::insert_batch(&db, &[row], consumers, kinds).await.unwrap();
    assert!(inserted[0].2);
    let jump_key = DeliveryKey { consumer_key: registration.consumer_key.into(), event_id: inserted[0].1.clone() };
    let jump_plan = match super::super::prepare::delivery(resources.clone(), jump_key.clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("new receipt already applied") };
    let grade = infinity_storage::dao::accounts::subscriptions::by_user(&db, fixture.account).await.unwrap();
    assert!(infinity_storage::dao::accounts::subscriptions::set_grade(&db, fixture.account, grade.grade, grade.omega_until, grade.grace_until, grade.revision).await.unwrap());
    let tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    assert!(matches!(progress::apply_once_tx(&tx, &mut Outbox::default(), &sde, &registration, jump_key.clone(), Some(jump_plan.as_ref()), ClaimMode::Blocking).await, Err(progress::ApplyError::Reprepare)));
    tx.rollback().await.unwrap();
    assert!(matches!(journal::delivery(&db, &jump_key).await.unwrap(), journal::DeliveryState::Pending(_)));
    let stale = match super::super::prepare::delivery(resources.clone(), jump_key.clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("receipt unexpectedly applied") };
    let bounds = infinity_storage::dao::daily_goals::periods::bounds(&db, occurrence).await.unwrap();
    let rows = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "day", bounds.day_start).await.unwrap();
    let other = rows.iter().find(|row| row.category == "ordinary").expect("assigned ordinary goal");
    let mut extra = (*other).clone();
    extra.generation += 1;
    extra.goal_id = infinity_social::daily_goals::ids::goal(fixture.character, extra.period_start, &extra.version, &extra.slot_key, extra.generation);
    assert!(infinity_storage::dao::daily_goals::instances::insert(&db, &extra).await.unwrap());
    let tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    assert!(matches!(progress::apply_once_tx(&tx, &mut Outbox::default(), &sde, &registration, jump_key.clone(), Some(stale.as_ref()), ClaimMode::Blocking).await, Err(progress::ApplyError::Reprepare)));
    tx.rollback().await.unwrap();
    assert!(matches!(journal::delivery(&db, &jump_key).await.unwrap(), journal::DeliveryState::Pending(_)));
    db.execute("DELETE FROM game.daily_goal_instances WHERE character_id=$1 AND goal_id=$2::text::uuid", &[&fixture.character, &extra.goal_id]).await.unwrap();
    let update = infinity_storage::dao::daily_goals::instances::ProgressUpdate { progress: other.progress, remainder: other.remainder.clone(), completed_at: other.completed_at, earned_omega: other.earned_omega, paid: other.paid, has_unclaimed: other.has_unclaimed };
    assert!(infinity_storage::dao::daily_goals::instances::update_progress(&db, fixture.character, &other.goal_id, other.revision, &update).await.unwrap());
    let tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    assert!(matches!(progress::apply_once_tx(&tx, &mut Outbox::default(), &sde, &registration, jump_key.clone(), Some(stale.as_ref()), ClaimMode::Blocking).await, Err(progress::ApplyError::Reprepare)));
    tx.rollback().await.unwrap();
    assert!(matches!(journal::delivery(&db, &jump_key).await.unwrap(), journal::DeliveryState::Pending(_)));
    let plan = match super::super::prepare::delivery(resources.clone(), jump_key.clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("receipt unexpectedly applied") };
    let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(fixture.character, sender);
    world.set_online_session(fixture.character, Some(infinity_core::session::OnlineSession { corp_account_key: None,
        character_id: fixture.character, user_id: Some(fixture.account), session_id: 1, ship_id: None, station_id: None,
        system_id: None, corporation_id: None, alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0,
    }));
    let mut notices = crate::gateway::tests::notice_stream(&world, [7; 16], fixture.character, 32);
    let result = db.transaction::<_, _, progress::ApplyError, Outbox, _, _, _>(|tx, outbox| {
        let sde = Arc::clone(&sde);
        let plan = Arc::clone(&plan);
        let key = jump_key.clone();
        Box::pin(async move { progress::apply_once_tx(tx, outbox, &sde, &registration, key, Some(plan.as_ref()), ClaimMode::Blocking).await })
    }, |value, outbox| async { crate::db::outbox::dispatch_world(value, outbox, &world).map_err(progress::ApplyError::from) }).await.unwrap();
    assert!(matches!(result, ApplyOutcome::Applied));
    use prost_reflect::ReflectMessage;
    let (_, first) = crate::gateway::tests::decode_notice(&notices.rx.try_recv().expect("progress notice"));
    let (_, second) = crate::gateway::tests::decode_notice(&notices.rx.try_recv().expect("completion notice"));
    assert_eq!(first.descriptor().full_name(), "eve_public.dailygoal.api.ProgressedNotice");
    assert_eq!(second.descriptor().full_name(), "eve_public.dailygoal.api.CompletedNotice");
    let rows = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "day", bounds.day_start).await.unwrap();
    let jump_goal = rows.iter().find(|row| infinity_social::daily_goals::frozen::validate(row).unwrap().template.key == "jump").expect("jump goal assigned");
    assert_eq!(jump_goal.progress, jump_goal.target);
    assert!(jump_goal.completed_at.is_some());
    let bonus = rows.iter().find(|row| row.category == "bonus").expect("assigned bonus");
    assert_eq!(bonus.progress, bonus.target);
    assert!(bonus.completed_at.is_some());
    let monthly = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "month", bounds.month_start).await.unwrap();
    assert_eq!(monthly.len(), 8);
    assert!(monthly.iter().all(|row| row.progress == 1));
    let sources = infinity_storage::dao::daily_goals::instances::completed_sources(&db, fixture.character, bounds.month_start, bounds.month_end).await.unwrap();
    assert_eq!(sources.iter().map(|source| source.period_start).collect::<Vec<_>>(), vec![bounds.day_start]);
    let source = SourceKey::canonical("DailyGoalCompleted", &jump_goal.goal_id, 0);
    let event = journal::source(&db, "business", source.as_str()).await.unwrap().expect("completion event");
    assert_eq!(event.ordinal, 0);
    assert!(matches!(super::super::prepare::delivery(resources.clone(), jump_key).await.unwrap(), PrepareOutcome::AlreadyApplied));
    use crate::lua::events::combat::{CombatEntity, CombatSlice, HpLayer};
    use infinity_core::binary_amount::BinaryAmount;
    let natural = FactContext { origin: FactOrigin::Natural, ..context };
    let actor = CombatEntity { item_id: 1, type_id: 1, incarnation: [1; 16], character_id: Some(fixture.character), corporation_id: None, alliance_id: None, faction_id: None };
    let recipient = CombatEntity { item_id: 2, type_id: 1, incarnation: [2; 16], character_id: None, corporation_id: None, alliance_id: None, faction_id: None };
    let half = BinaryAmount { coefficient: "1".into(), exponent: -1 };
    let slice = |index, at| CombatSlice { index, qualification_epoch: 0, boundary_at: at, active_until: at, first_occurred_at: at, last_occurred_at: at, successful_count: 1, amount: half.clone() };
    let next_day = occurrence + infinity_core::consts::FILETIME_DAY;
    let damage = GameEvent::DamageApplied { char_id: Some(fixture.character), context: natural, source: actor, target: recipient, module_id: None, weapon_type_id: None, effect_id: None, layer: HpLayer::Shield, slices: vec![slice(0, occurrence), slice(1, occurrence + 1), slice(2, next_day)] };
    let row = JournalEvent { source_namespace: "business".into(), source_key: format!("DamageApplied:{wreck}:1:0:0:0"), schema_version: progress::codec::SCHEMA_VERSION, kind: damage.kind().into(), occurred_at: occurrence, recorded_at: now, payload: progress::codec::encode(&damage).unwrap(), context: serde_json::to_string(&natural).unwrap(), origin: natural.origin.as_str().into(), ordinal: 0, subject_character_id: Some(fixture.character) };
    let inserted = journal::insert_batch(&db, &[row], consumers, kinds).await.unwrap();
    assert!(inserted[0].2);
    let damage_key = DeliveryKey { consumer_key: registration.consumer_key.into(), event_id: inserted[0].1.clone() };
    let plan = match super::super::prepare::delivery(resources.clone(), damage_key.clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("new damage receipt already applied") };
    let result = db.transaction::<_, _, progress::ApplyError, Outbox, _, _, _>(|tx, outbox| {
        let sde = Arc::clone(&sde);
        let plan = Arc::clone(&plan);
        let key = damage_key.clone();
        Box::pin(async move { progress::apply_once_tx(tx, outbox, &sde, &registration, key, Some(plan.as_ref()), ClaimMode::Blocking).await })
    }, |value, outbox| async { crate::db::outbox::dispatch_world(value, outbox, &world).map_err(progress::ApplyError::from) }).await.unwrap();
    assert!(matches!(result, ApplyOutcome::Applied));
    let first_day = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "day", bounds.day_start).await.unwrap();
    let second_bounds = infinity_storage::dao::daily_goals::periods::bounds(&db, next_day).await.unwrap();
    let second_day = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "day", second_bounds.day_start).await.unwrap();
    let first_goal = first_day.iter().find(|row| infinity_social::daily_goals::frozen::validate(row).unwrap().template.key == "damage").unwrap();
    let second_goal = second_day.iter().find(|row| infinity_social::daily_goals::frozen::validate(row).unwrap().template.key == "damage").unwrap();
    assert_eq!(first_goal.progress, 1);
    assert_eq!(first_goal.remainder.coefficient, "0");
    assert_eq!(second_goal.progress, 0);
    assert_eq!(second_goal.remainder, half);
    assert!(matches!(super::super::prepare::delivery(resources.clone(), damage_key).await.unwrap(), PrepareOutcome::AlreadyApplied));
    // The two plans contain different daily rows but the same eight month rows.
    let mut day_keys = Vec::new();
    for at in [occurrence, next_day] {
        let id = i64::try_from(crate::handshake::random_u64() & i64::MAX as u64).unwrap().max(1);
        let event = GameEvent::Jumped { char_id: fixture.character, ship_id: 2, from_system_id: 3, to_system_id: 4 };
        let row = JournalEvent { source_namespace: "business".into(), source_key: format!("Jumped:{id}"), schema_version: progress::codec::SCHEMA_VERSION, kind: event.kind().into(), occurred_at: at, recorded_at: now, payload: progress::codec::encode(&event).unwrap(), context: "{}".into(), origin: "server".into(), ordinal: 0, subject_character_id: Some(fixture.character) };
        let inserted = journal::insert_batch(&db, &[row], consumers, kinds).await.unwrap();
        assert!(inserted[0].2);
        day_keys.push(DeliveryKey { consumer_key: registration.consumer_key.into(), event_id: inserted[0].1.clone() });
    }
    let first_plan = match super::super::prepare::delivery(resources.clone(), day_keys[0].clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("new receipt already applied") };
    let second_plan = match super::super::prepare::delivery(resources.clone(), day_keys[1].clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("new receipt already applied") };
    let (client2, connection2) = tokio_postgres::connect(&crate::tests::database::test_database().url, tokio_postgres::NoTls).await.unwrap();
    let mut wrapper2 = deadpool_postgres::ClientWrapper::new(client2, tokio::spawn(async move { connection2.await.unwrap(); }));
    let tx1 = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    let tx2 = crate::db::Transaction::from(wrapper2.transaction().await.unwrap());
    first_plan.prelock(&tx1).await.unwrap();
    tx2.batch_execute("SET LOCAL lock_timeout = '100ms'").await.unwrap();
    assert!(matches!(second_plan.prelock(&tx2).await, Err(progress::ApplyError::Call(_))));
    tx2.rollback().await.unwrap();
    tx1.rollback().await.unwrap();
    for key in day_keys {
        let plan = match super::super::prepare::delivery(resources.clone(), key.clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("receipt unexpectedly applied") };
        let result = db.transaction::<_, _, progress::ApplyError, Outbox, _, _, _>(|tx, outbox| {
            let sde = Arc::clone(&sde);
            let plan = Arc::clone(&plan);
            let key = key.clone();
            Box::pin(async move { progress::apply_once_tx(tx, outbox, &sde, &registration, key, Some(plan.as_ref()), ClaimMode::Blocking).await })
        }, |value, outbox| async { crate::db::outbox::dispatch_world(value, outbox, &world).map_err(progress::ApplyError::from) }).await.unwrap();
        assert!(matches!(result, ApplyOutcome::Applied));
    }
    let sources = infinity_storage::dao::daily_goals::instances::completed_sources(&db, fixture.character, bounds.month_start, bounds.month_end).await.unwrap();
    let dates: std::collections::BTreeSet<_> = sources.iter().map(|source| source.period_start).collect();
    assert_eq!(dates, [bounds.day_start, second_bounds.day_start].into_iter().collect());
    world.unregister_pilot_generation(fixture.character, Some(1));
    db.execute("DELETE FROM game.daily_goal_rewards WHERE goal_id IN (SELECT goal_id FROM game.daily_goal_instances WHERE character_id=$1)", &[&fixture.character]).await.unwrap();
    db.execute("DELETE FROM game.daily_goal_instances WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    db.execute("DELETE FROM game.daily_goal_periods WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    // Journal rows are append-only; only the test's profile and account are removed.
    db.execute("DELETE FROM game.characters WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&fixture.account]).await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock; run this exact test in its own process"]
async fn retained_completion_matchers_filter_real_virtual_cascades() {
    const CHILD: &str = "INFINITY_DAILY_RESTRICTED_CASCADE_CHILD";
    let scenario = match std::env::var(CHILD) {
        Ok(value) => value,
        Err(_) => {
            for value in ["uuid", "category", "defaults"] {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "services::daily_goals::progress::tests::prepared::retained_completion_matchers_filter_real_virtual_cascades", "--ignored", "--nocapture"])
                    .env(CHILD, value).status().unwrap();
                assert!(status.success());
            }
            return;
        }
    };
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    use crate::lua::tests::daily_goals as fixture_host;
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let current = infinity_core::time::filetime_now();
    let now = infinity_storage::dao::daily_goals::periods::bounds(&db, current).await.unwrap().month_end + infinity_core::consts::FILETIME_DAY + 1;
    let bounds = infinity_storage::dao::daily_goals::periods::bounds(&db, now).await.unwrap();
    let nonce = crate::handshake::random_u64();
    let version = format!("restricted-test-{nonce}");
    let ordinary = infinity_social::daily_goals::ids::goal(fixture.character, bounds.day_start, &version, "ordinary:0", 0);
    let other = infinity_social::daily_goals::ids::goal(fixture.character, bounds.day_start, &version, "ordinary:1", 0);
    let bonus = infinity_social::daily_goals::ids::goal(fixture.character, bounds.day_start, &version, "bonus", 0);
    let root = std::env::temp_dir().join(format!("daily-restricted-{nonce}"));
    fixture_host::source(&root, &version, false);
    let mut data: serde_json::Value = serde_json::from_str(include_str!("../../../../../lua/content/daily_goals/data/daily_goals.json")).unwrap();
    data["version"] = version.clone().into();
    if scenario != "defaults" {
        data["bonus"]["target"] = 1.into();
        data["bonus"]["method"]["entries"][0]["goal"] = serde_json::json!({"kind":"goal", "uuid":ordinary.to_uppercase()});
        if scenario == "category" { data["bonus"]["method"]["entries"][0]["category"] = serde_json::json!({"kind":"bonus"}); }
        data["monthly_base"][0]["method"]["entries"][0]["goal"] = serde_json::json!({"kind":"goal", "uuid":bonus.to_uppercase()});
    }
    std::fs::write(root.join("content/daily_goals/data/daily_goals.json"), serde_json::to_vec(&data).unwrap()).unwrap();
    let registry = progress::Registry::new(vec![], vec![]).unwrap();
    let (db, resources) = fixture_host::environment(&root, registry).await;
    let outcome = crate::services::daily_goals::assignment::ensure_at(&resources, fixture.account, fixture.character, now, false).await.unwrap();
    let day = outcome.day.unwrap();
    let month = outcome.month.unwrap();
    let initial = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "day", day.period_start).await.unwrap();
    if scenario != "defaults" {
        let historical_day = bounds.month_start;
        let mut historical = initial.iter().find(|goal| goal.goal_id == bonus).unwrap().clone();
        historical.goal_id = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into();
        historical.period_start = historical_day;
        historical.period_end = historical_day + infinity_core::consts::FILETIME_DAY;
        let historical_period = infinity_storage::dao::daily_goals::periods::PeriodRow {
            period_start: historical.period_start, period_end: historical.period_end,
            assigned_at: historical_day, ..day.clone()
        };
        assert!(infinity_storage::dao::daily_goals::periods::insert(&db, &historical_period).await.unwrap());
        historical.progress = historical.target;
        historical.completed_at = Some(now);
        assert!(infinity_storage::dao::daily_goals::instances::insert(&db, &historical).await.unwrap());
    }
    apply_paid(&resources, fixture.account, fixture.character, &other, now).await;
    let first_day = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "day", day.period_start).await.unwrap();
    let first_month = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "month", month.period_start).await.unwrap();
    assert_eq!(first_day.iter().find(|goal| goal.goal_id == bonus).unwrap().progress, if scenario == "defaults" { 1 } else { 0 });
    let restricted = first_month.iter().find(|goal| goal.slot_key == "base:0").unwrap().goal_id.clone();
    let unrestricted = first_month.iter().find(|goal| goal.slot_key == "base:1").unwrap().goal_id.clone();
    assert_eq!(first_month.iter().find(|goal| goal.goal_id == restricted).unwrap().progress, 0);
    assert_eq!(first_month.iter().find(|goal| goal.goal_id == unrestricted).unwrap().progress, if scenario == "defaults" { 0 } else { 1 });
    apply_paid(&resources, fixture.account, fixture.character, &ordinary, now).await;
    let second_day = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "day", day.period_start).await.unwrap();
    let second_month = infinity_storage::dao::daily_goals::instances::period(&db, fixture.character, "month", month.period_start).await.unwrap();
    if scenario == "uuid" || scenario == "defaults" {
        let bonus = second_day.iter().find(|goal| goal.goal_id == bonus).unwrap();
        assert_eq!(bonus.progress, if scenario == "defaults" { 2 } else { 1 });
        assert!(bonus.completed_at.is_some());
        assert_eq!(second_month.iter().find(|goal| goal.goal_id == restricted).unwrap().progress, 1);
        assert_eq!(second_month.iter().find(|goal| goal.goal_id == unrestricted).unwrap().progress, if scenario == "defaults" { 1 } else { 2 });
    } else {
        assert_eq!(second_day.iter().find(|goal| goal.goal_id == bonus).unwrap().progress, 0);
        assert_eq!(second_month.iter().find(|goal| goal.goal_id == restricted).unwrap().progress, 0);
    }
    db.execute("DELETE FROM game.daily_goal_rewards WHERE goal_id IN (SELECT goal_id FROM game.daily_goal_instances WHERE character_id=$1)", &[&fixture.character]).await.unwrap();
    db.execute("DELETE FROM game.daily_goal_instances WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    db.execute("DELETE FROM game.daily_goal_periods WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    db.execute("DELETE FROM game.characters WHERE character_id=$1", &[&fixture.character]).await.unwrap();
    db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&fixture.account]).await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock; run this exact test in its own process"]
async fn deployment_stop_acknowledges_facts_without_progress_or_assignment() {
    const CHILD: &str = "INFINITY_DAILY_STOPPED_PROGRESS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "services::daily_goals::progress::tests::prepared::deployment_stop_acknowledges_facts_without_progress_or_assignment", "--ignored", "--nocapture"])
            .env(CHILD, "1").status().unwrap();
        assert!(status.success());
        return;
    }
    let mut config = infinity_config::game::GameConfig::default();
    config.daily_goals.enabled = false;
    crate::tests::init_config_with(config);
    let nonce = crate::handshake::random_u64();
    let root = std::env::temp_dir().join(format!("daily-stop-{nonce}"));
    crate::lua::tests::daily_goals::source(&root, &format!("stopped-{nonce}"), false);
    let registration = super::super::registration();
    let (db, mut daily) = crate::lua::tests::daily_goals::environment(&root, progress::Registry::new(vec![], vec![registration]).unwrap()).await;
    let owner = crate::services::tests::fixture::create(&db).await.unwrap();
    let now = infinity_core::time::filetime_now();
    // Issue the pre-stop state through the actual assignment operation.
    daily.config.enabled = true;
    let assigned = crate::services::daily_goals::assignment::ensure_at(&daily, owner.account, owner.character, now, false).await.unwrap();
    let bounds = assigned.bounds;
    let before = infinity_storage::dao::daily_goals::instances::period(&db, owner.character, "day", bounds.day_start).await.unwrap();
    daily.config.enabled = false;
    let future = crate::services::daily_goals::assignment::ensure_at(&daily, owner.account, owner.character, bounds.day_end, false).await.unwrap();
    assert!(!future.created && future.day.is_none());
    let event = GameEvent::Jumped { char_id: owner.character, ship_id: 2, from_system_id: 3, to_system_id: 4 };
    let row = JournalEvent { source_namespace: "business".into(), source_key: format!("Jumped:daily-stop-{nonce}"), schema_version: progress::codec::SCHEMA_VERSION, kind: event.kind().into(), occurred_at: now, recorded_at: now, payload: progress::codec::encode(&event).unwrap(), context: "{}".into(), origin: "server".into(), ordinal: 0, subject_character_id: Some(owner.character) };
    let (consumers, kinds) = db.progress_registry().subscription_arrays();
    let inserted = journal::insert_batch(&db, &[row], consumers, kinds).await.unwrap();
    let key = DeliveryKey { consumer_key: registration.consumer_key.into(), event_id: inserted[0].1.clone() };
    let resources = ContentProgressResources { db: db.clone(), sde: daily.sde.clone(), world: daily.world.clone(), policies: daily.policies.clone() };
    let plan = match super::super::prepare::delivery(resources, key.clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("new receipt already applied") };
    let sde = daily.sde.clone();
    db.transaction::<_, _, progress::ApplyError, Outbox, _, _, _>(|tx, outbox| {
        let plan = plan.clone(); let key = key.clone(); let sde = sde.clone();
        Box::pin(async move {
            assert!(matches!(progress::apply_once_tx(tx, outbox, &sde, &registration, key, Some(plan.as_ref()), ClaimMode::Blocking).await?, ApplyOutcome::Applied));
            Ok(())
        })
    }, |(), outbox| std::future::ready(crate::db::outbox::dispatch_world((), outbox, &daily.world).map_err(progress::ApplyError::from))).await.unwrap();
    assert!(matches!(journal::delivery(&db, &key).await.unwrap(), journal::DeliveryState::Applied));
    assert_eq!(infinity_storage::dao::daily_goals::instances::period(&db, owner.character, "day", bounds.day_start).await.unwrap(), before);
    assert!(infinity_storage::dao::daily_goals::periods::get(&db, owner.character, "day", bounds.day_end).await.unwrap().is_none());
    for sql in [
        "DELETE FROM game.daily_goal_rewards WHERE goal_id IN (SELECT goal_id FROM game.daily_goal_instances WHERE character_id=$1)",
        "DELETE FROM game.daily_goal_instances WHERE character_id=$1",
        "DELETE FROM game.daily_goal_periods WHERE character_id=$1",
    ] { db.execute(sql, &[&owner.character]).await.unwrap(); }
    crate::services::tests::fixture::cleanup(&db, owner).await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
