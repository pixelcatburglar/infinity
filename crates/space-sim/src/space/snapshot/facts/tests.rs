#[cfg(feature = "tests-space")]
use infinity_core::time::MILLISECONDS_PER_SECOND;
use super::*;
#[cfg(feature = "tests-space")] use crate::lua::events::combat::CombatEntity;
#[cfg(feature = "tests-space")] use infinity_service::facts::{FactContext, FactOrigin};
use crate::space::combat_facts::CombatFacts;
#[cfg(feature = "tests-space")] use crate::space::combat_facts::CombatSource;
#[cfg(feature = "tests-space")] use crate::space::tests::system_selection::public_static_system;

#[cfg(feature = "tests-effects")]
pub(crate) fn facts_test_init(system: &mut System, key_capacity: usize, handle_capacity: usize) {
    assert!(system.combat_facts.is_none());
    system.combat_facts = Some(CombatFacts::new(crate::handshake::random_u64(), system.id, key_capacity, handle_capacity));
}

#[cfg(feature = "tests-space")]
fn entity(id: i64) -> CombatEntity {
    CombatEntity { item_id: id, type_id: 1, incarnation: [1; 16], character_id: Some(id), corporation_id: None, alliance_id: None, faction_id: None }
}
#[cfg(feature = "tests-space")]
fn source(sequence: u64) -> CombatSource {
    let mut activation = [0; 16]; activation[15] = 1;
    CombatSource { actual_actor_character: Some(1), entity: entity(1),
        controller_assembly_id: None,
        context: FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: Some(1), ship_type_id: Some(1), system_id: Some(1), station_id: None, origin: FactOrigin::Natural },
        source_is_npc: false, npc_security_multiplier: Some(crate::npc_security::FrozenMultiplier::new(1.0).unwrap()), controller_incarnation: Some([1; 16]),
        module_id: Some(2), effect_id: Some(3), weapon_type_id: Some(4), activation, sequence }
}
#[cfg(feature = "tests-space")]
fn hit_source(facts: &mut CombatFacts, source: CombatSource, at: i64) {
    let target = entity(2);
    facts.reserve_attempt(&source).unwrap();
    let mut reservation = facts.reserve_damage(source, &target, at).unwrap();
    facts.commit_damage(&mut reservation, &target, [1.0, 0.0, 0.0], false).unwrap();
    facts.release(reservation);
    facts.finish_attempt(&source);
}
#[cfg(feature = "tests-space")]
fn hit(facts: &mut CombatFacts, sequence: u64, at: i64) {
    hit_source(facts, source(sequence), at);
}

#[cfg(feature = "tests-space")] #[test]
fn empty_capture_has_no_frame() {
    crate::tests::init_config();
    let mut system = System::default();
    assert!(capture_fact_checkpoint(&mut system).unwrap().is_none());
}

#[cfg(feature = "tests-space")] #[test]
fn sealed_frame_ack_keeps_later_mutations_and_existing_cadence() {
    crate::tests::init_config();
    let mut system = System::default();
    let mut facts = CombatFacts::new(7, 1, 32, 4);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    let at = system.combat_fact_time();
    hit(&mut facts, 0, at);
    system.combat_facts = Some(facts);
    assert!(!system.is_cold(false));
    system.tick(1);
    let due = system.snapshot_due;
    assert_eq!(due, 1 + infinity_config::game().space.position_snapshot_secs * infinity_core::time::MILLISECONDS_PER_SECOND);
    let frame = capture_fact_checkpoint(&mut system).unwrap().unwrap();
    hit(system.combat_facts.as_mut().unwrap(), 1, at);
    frame.acknowledge(&mut system, &Default::default());
    assert!(system.combat_facts.as_ref().unwrap().is_dirty());
    assert_eq!(system.snapshot_due, due);
}


#[cfg(feature = "tests-space")] #[test]
fn full_handle_drain_preserves_low_level_reserved_rows() {
    crate::tests::init_config();
    let mut system = System::default();
    let mut facts = CombatFacts::new(7, 1, 32, 1);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    let at = system.combat_fact_time();
    hit(&mut facts, 0, at);
    // Low-level capture preflight only: production reservations are committed and
    // released within one actor turn, before any checkpoint mailbox can run.
    let target = entity(3);
    let source = source(1);
    facts.reserve_attempt(&source).unwrap();
    let mut reserved = facts.reserve_damage(source, &target, at).unwrap();
    facts.commit_damage(&mut reserved, &target, [1.0, 0.0, 0.0], false).unwrap();
    system.combat_facts = Some(facts);
    let first = capture_fact_checkpoint(&mut system).unwrap().unwrap();
    system.combat_facts.as_mut().unwrap().release(reserved);
    system.combat_facts.as_mut().unwrap().finish_attempt(&source);
    let retry = capture_fact_checkpoint(&mut system).unwrap().unwrap();
    assert!(Arc::ptr_eq(&first.batches[0], &retry.batches[0]));
    assert!(!system.is_cold(false));
    retry.acknowledge(&mut system, &Default::default());
    assert_eq!(system.combat_facts.as_ref().unwrap().batch_count(), 0);
    assert!(system.combat_facts.as_ref().unwrap().is_dirty());
    assert!(capture_fact_checkpoint(&mut system).unwrap().is_some());
}

#[cfg(feature = "tests-space")] #[test]
fn invalid_capture_refuses_without_discarding_active_facts() {
    crate::tests::init_config();
    let mut system = System::default();
    let mut facts = CombatFacts::new(7, 1, 32, 4);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    hit(&mut facts, 0, infinity_core::time::filetime_from_unix_ms(10));
    system.combat_facts = Some(facts);
    assert!(matches!(capture_fact_checkpoint_at(&mut system, infinity_core::time::filetime_from_unix_ms(0)), Err(Refusal::Invalid)));
    assert!(system.combat_facts.as_ref().unwrap().is_dirty());
    assert!(!system.is_cold(false));
}

#[cfg(feature = "tests-space")] #[test]
fn mailbox_fact_capture_uses_actor_clock_before_next_tick() {
    crate::tests::init_config();
    let mut system = System::default();
    let mut facts = CombatFacts::new(7, 1, 32, 4);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    let accepted_at = system.combat_fact_time();
    hit(&mut facts, 0, accepted_at);
    system.combat_facts = Some(facts);
    let frame = capture_fact_checkpoint(&mut system).unwrap().unwrap();
    let events = frame.batches[0].events();
    match &events[0].event {
        crate::lua::events::GameEvent::DamageApplied { slices, .. } => {
            assert!(slices[0].active_until >= slices[0].last_occurred_at);
            assert_eq!(slices[0].last_occurred_at, accepted_at);
        }
        _ => panic!("expected damage fact"),
    }
}

#[cfg(feature = "tests-space")] #[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database"]
async fn canonical_receipt_rejects_divergent_ordinal_and_rollback_retains_frame() {
    crate::tests::init_config();
    let mut system = System::default();
    let mut facts = CombatFacts::new(crate::handshake::random_u64(), 1, 32, 4);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    hit(&mut facts, 0, system.combat_fact_time());
    system.combat_facts = Some(facts);
    let frame = capture_fact_checkpoint(&mut system).unwrap().unwrap();
    let cfg = crate::tests::database::test_database();
    let (mut client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move { connection.await.unwrap(); });
    let tx = client.transaction().await.unwrap();
    assert!(!frame.is_committed(&tx).await.unwrap());
    let captured = frame.batches[0].events();
    assert_eq!(captured.len(), 2);
    assert!(matches!(&captured[1].event, crate::lua::events::GameEvent::CombatActionsApplied { actions, .. }
        if actions.len() == 1 && actions[0].settlement.sequence == 0
            && actions[0].amounts[0] == infinity_core::binary_amount::BinaryAmount::from_f64(1.0).unwrap()));
    let key = SourceKey::canonical(captured[1].event.kind(), captured[1].identity, captured[1].ordinal);
    let journals: Vec<_> = captured.into_iter().map(|captured| {
        let key = SourceKey::canonical(captured.event.kind(), captured.identity, captured.ordinal);
        let (at, context) = crate::lua::events::combat::metadata(&captured.event).unwrap();
        crate::dao::progress::JournalEvent {
            source_namespace: "business".into(), source_key: key.as_str().into(),
            schema_version: crate::progress::codec::SCHEMA_VERSION, kind: captured.event.kind().into(),
            occurred_at: at, recorded_at: at, payload: crate::progress::codec::encode(&captured.event).unwrap(),
            context: serde_json::to_string(context).unwrap(), origin: context.origin.as_str().into(),
            ordinal: captured.ordinal, subject_character_id: crate::lua::events::combat::subject(&captured.event),
        }
    }).collect();
    crate::dao::progress::insert_batch(&tx, &journals, &[], &[]).await.unwrap();
    assert!(frame.is_committed(&tx).await.unwrap());
    tx.execute("UPDATE game.progress_events SET ordinal = ordinal + 1 WHERE source_namespace = 'business' AND source_key = $1", &[&key.as_str()]).await.unwrap();
    assert!(matches!(frame.is_committed(&tx).await, Err(infinity_storage::Error::Progress(_))));
    tx.rollback().await.unwrap();
    assert_eq!(system.combat_facts.as_ref().unwrap().batch_count(), 1);
    assert!(Arc::ptr_eq(&frame.batches[0], &capture_fact_checkpoint(&mut system).unwrap().unwrap().batches[0]));
}

#[cfg(feature = "tests-space")] #[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database"]
async fn fact_and_condition_rollback_together_on_collision() {
    crate::tests::init_config();
    let mut system = System::default();
    let mut facts = CombatFacts::new(crate::handshake::random_u64(), 1, 32, 4);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    hit(&mut facts, 0, system.combat_fact_time());
    system.combat_facts = Some(facts);
    let mut frame = capture_fact_checkpoint(&mut system).unwrap().unwrap();
    let cfg = crate::tests::database::test_database();
    let (client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let mut wrapper = deadpool_postgres::ClientWrapper::new(client, tokio::spawn(async move { connection.await.unwrap(); }));
    let mut tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    let item = infinity_storage::dao::items::creation::positioned(&tx, 1, 1, 1, [0.0; 3]).await.unwrap();
    Arc::get_mut(&mut frame).unwrap().conditions.push(combat::squadron::DirtyConditionCapture::Single(combat::squadron::SingleCapture {
        item_id: item, generation: 1, revision: 1, shield: 5.0, armor_damage: 2.0, hull_damage: 1.0, sampled_at: 1,
    }));
    let own = combat::ActorConditionSnapshot {
        item_id: item, generation: 1, revision: 2, saved_revision: 0, sampled_at: 1, contributions: Vec::new(),
        health: crate::space::combat::Health::Single(crate::services::combat::groups_health::Condition {
            stats: crate::services::combat::groups_health::ShipStats { max: [10.0; 3], resonance: [[1.0; 4]; 3], shield_tau_ms: 1.0, shield_uniformity: 1.0 },
            now: [9.0, 8.0, 7.0], shield_at: 1,
        }),
        loaded: Vec::new(),
        modules: Vec::new(),
        cargo: Vec::new(),
        cargo_view: Vec::new(),
    };
    let savepoint = tx.transaction().await.unwrap();
    let mut outbox = Outbox::<()>::default();
    let ids = crate::services::combat::checkpoint_conditions_in(&savepoint, &mut outbox, 1, &[own], Some(&frame)).await.unwrap();
    assert_eq!(ids.singles.as_slice(), &[item]);
    crate::progress::prepare_batch(&mut outbox, &savepoint, 1, &crate::progress::Registry::default()).await.unwrap();
    assert!(frame.is_committed(&savepoint).await.unwrap());
    let values = infinity_storage::dao::items::dogma::overrides(&savepoint, item).await.unwrap();
    assert_eq!(values.len(), 3);
    assert_eq!(values.iter().find(|row| row.attribute_id == infinity_core::consts::dogma::ATTR_SHIELD_CHARGE).unwrap().value, 9.0);
    assert!(!frame.verified_checkpoint(&savepoint).await.unwrap().saved(item));
    let attributes = [infinity_core::consts::dogma::ATTR_SHIELD_CHARGE, infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE, infinity_core::consts::dogma::ATTR_HULL_DAMAGE];
    infinity_storage::dao::items::dogma::save_conditions(&savepoint, 1, &attributes, &[(item, [5.0, 2.0, 1.0], 1)]).await.unwrap();
    assert!(frame.verified_checkpoint(&savepoint).await.unwrap().saved(item));
    savepoint.rollback().await.unwrap();
    assert!(!frame.is_committed(&tx).await.unwrap());
    assert!(infinity_storage::dao::items::dogma::overrides(&tx, item).await.unwrap().is_empty());

    let captured = frame.batches[0].events().pop().unwrap();
    let key = SourceKey::canonical(captured.event.kind(), captured.identity, captured.ordinal);
    let (at, context) = crate::lua::events::combat::metadata(&captured.event).unwrap();
    let conflicting = crate::dao::progress::JournalEvent {
        source_namespace: "business".into(), source_key: key.as_str().into(),
        schema_version: crate::progress::codec::SCHEMA_VERSION, kind: captured.event.kind().into(),
        occurred_at: at, recorded_at: at, payload: crate::progress::codec::encode(&captured.event).unwrap(),
        context: serde_json::to_string(context).unwrap(), origin: context.origin.as_str().into(),
        ordinal: captured.ordinal + 1, subject_character_id: crate::lua::events::combat::subject(&captured.event),
    };
    crate::dao::progress::insert_batch(&tx, &[conflicting], &[], &[]).await.unwrap();
    let savepoint = tx.transaction().await.unwrap();
    let mut outbox = Outbox::<()>::default();
    crate::services::combat::checkpoint_conditions_in(&savepoint, &mut outbox, 1, &[], Some(&frame)).await.unwrap();
    assert!(crate::progress::prepare_batch(&mut outbox, &savepoint, 2, &crate::progress::Registry::default()).await.is_err());
    savepoint.rollback().await.unwrap();
    assert!(infinity_storage::dao::items::dogma::overrides(&tx, item).await.unwrap().is_empty());
    assert_eq!(system.combat_facts.as_ref().unwrap().batch_count(), 1);
    tx.rollback().await.unwrap();
}

#[cfg(feature = "tests-space")] #[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database"]
async fn busy_gate_retains_frozen_fact_and_uses_existing_deadline() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut system = System::default();
    let mut facts = CombatFacts::new(7, 1, 32, 4);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    hit(&mut facts, 0, system.combat_fact_time());
    system.combat_facts = Some(facts);
    let frame = capture_fact_checkpoint(&mut system).unwrap().unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let gate = Arc::new(tokio::sync::Mutex::new(()));
    let guard = gate.clone().lock_owned().await;
    system.snapshot_context = Some(Context { tx: tx.downgrade(), gate, state: Arc::new(actor::lifecycle::ActorState::default()), db });
    system.tick(1);
    let interval = infinity_config::game().space.position_snapshot_secs * MILLISECONDS_PER_SECOND;
    let due = system.snapshot_due;
    system.tick(due);
    assert_eq!(system.snapshot_due, due + interval);
    assert!(Arc::ptr_eq(&frame.batches[0], &system.combat_facts.as_ref().unwrap().pending_batches()[0]));
    assert!(!system.is_cold(false));
    drop(guard);
}

#[cfg(feature = "tests-space")] #[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database"]
async fn committed_old_frame_reconciliation_does_not_restore_old_hp() {
    crate::tests::init_config();
    let mut system = System::default();
    let mut facts = CombatFacts::new(crate::handshake::random_u64(), 1, 32, 4);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    hit(&mut facts, 0, system.combat_fact_time());
    system.combat_facts = Some(facts);
    let mut frame = capture_fact_checkpoint(&mut system).unwrap().unwrap();
    let cfg = crate::tests::database::test_database();
    let (client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let mut wrapper = deadpool_postgres::ClientWrapper::new(client, tokio::spawn(async move { connection.await.unwrap(); }));
    let tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    let item = infinity_storage::dao::items::creation::positioned(&tx, 1, 1, 1, [0.0; 3]).await.unwrap();
    Arc::get_mut(&mut frame).unwrap().conditions.push(combat::squadron::DirtyConditionCapture::Single(combat::squadron::SingleCapture {
        item_id: item, generation: 1, revision: 1, shield: 5.0, armor_damage: 2.0, hull_damage: 1.0, sampled_at: 1,
    }));
    let mut outbox = Outbox::<()>::default();
    let ids = crate::services::combat::checkpoint_conditions_in(&tx, &mut outbox, 1, &[], Some(&frame)).await.unwrap();
    crate::progress::prepare_batch(&mut outbox, &tx, 1, &crate::progress::Registry::default()).await.unwrap();
    frame.acknowledge(&mut system, &ids);
    let attrs = [infinity_core::consts::dogma::ATTR_SHIELD_CHARGE, infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE, infinity_core::consts::dogma::ATTR_HULL_DAMAGE];
    infinity_storage::dao::items::dogma::save_conditions(&tx, 1, &attrs, &[(item, [3.0, 4.0, 2.0], 2)]).await.unwrap();
    if !frame.is_committed(&tx).await.unwrap() {
        let mut retry = Outbox::<()>::default();
        crate::services::combat::checkpoint_conditions_in(&tx, &mut retry, 1, &[], Some(&frame)).await.unwrap();
    }
    let values = infinity_storage::dao::items::dogma::overrides(&tx, item).await.unwrap();
    assert_eq!(values.iter().find(|row| row.attribute_id == attrs[0]).unwrap().value, 3.0);
    assert_eq!(values.iter().find(|row| row.attribute_id == attrs[1]).unwrap().value, 4.0);
    tx.rollback().await.unwrap();
}

#[cfg(feature = "tests-space")] #[tokio::test]
#[ignore = "requires performance testing enabled and a dedicated database; run this exact test in its own process"]
async fn refused_fact_flush_retains_actor_until_capture_succeeds() {
    let cfg = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    assert!(cfg.gm.performance_testing);
    infinity_config::init_game(cfg.game_config()).unwrap();
    let db = Db::connect(&cfg.database).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let id = public_static_system(&sde, 0);
    let world = World::new(db.clone(), sde, 0);
    world.system(id).await.unwrap();
    let mut facts = CombatFacts::new(crate::handshake::random_u64(), id, 32, 4);
    let mut activation = [0; 16]; activation[15] = 1;
    facts.register_source(activation, 1, 0).unwrap();
    let mut source = source(0);
    source.context.system_id = Some(id);
    let fact_at = infinity_core::time::filetime_now() + infinity_core::consts::FILETIME_HOUR;
    hit_source(&mut facts, source, fact_at);
    let old = world.running(id).unwrap();
    let sender = old.tx.downgrade();
    drop(old);
    world.with(id, move |s| s.combat_facts = Some(facts)).await.unwrap();
    // The unsealed future fact refuses the flush; the actor and its dirty facts stay.
    let report = world.unload_idle_systems().await.unwrap();
    assert_eq!(report, crate::space::unload::UnloadReport { total: 1, failed: 1, ..Default::default() });
    assert!(world.with(id, |s| s.combat_facts.as_ref().is_some_and(|f| f.is_dirty() && f.batch_count() == 0)).await.unwrap());
    let key = world.with(id, move |s| {
        s.nativefact_clock = s.nativefact_clock.max(fact_at);
        let event = capture_fact_checkpoint(s).unwrap().unwrap().batches[0].events().pop().unwrap();
        SourceKey::canonical(event.event.kind(), event.identity, event.ordinal)
    }).await.unwrap();
    let report = world.unload_idle_systems().await.unwrap();
    assert_eq!(report, crate::space::unload::UnloadReport { total: 1, unloaded: 1, ..Default::default() });
    assert!(sender.upgrade().is_none());
    let count = db.query_one("SELECT count(*) AS n FROM game.progress_events WHERE source_namespace = 'business' AND source_key = $1",
        &[&key.as_str()]).await.unwrap();
    assert_eq!(count.get::<_, i64>("n"), 1);
    db.execute("DELETE FROM game.progress_events WHERE source_namespace = 'business' AND source_key = $1",
        &[&key.as_str()]).await.unwrap();
}

#[cfg(feature = "tests-space")] #[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database"]
async fn squadron_checkpoint_saves_existing_members_and_loss_fence_saves_none() {
    crate::tests::init_config();
    let cfg = crate::tests::database::test_database();
    let (client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let mut wrapper = deadpool_postgres::ClientWrapper::new(client, tokio::spawn(async move { connection.await.unwrap(); }));
    let mut tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    let item = infinity_storage::dao::items::creation::positioned(&tx, 1, 1, 1, [0.0; 3]).await.unwrap();
    tx.execute("INSERT INTO game.lua_content_versions (namespace, version, schema_version, compiler_identity, fingerprint) VALUES ('fighters','1/digest',1,'fighters-policy-v1',decode(repeat('00',32),'hex')) ON CONFLICT DO NOTHING", &[]).await.unwrap();
    infinity_storage::dao::fighters::insert(&tx, &infinity_storage::dao::fighters::Squadron { item_id: item, content_namespace: "fighters".into(), content_version: "1/digest".into(), roster_generation: 1, controller_ship_id: None, controller_character_id: None, control_epoch: 0, state: "READY".into(), revision: 0 }).await.unwrap();
    for (ordinal, incarnation) in [(0, 11), (1, 12)] {
        infinity_storage::dao::fighters::members::insert(&tx, &infinity_storage::dao::fighters::members::Member { squadron_id: item, roster_generation: 1, ordinal, member_incarnation: incarnation, shield: 1.0, checkpoint_revision: 0 }).await.unwrap();
    }
    let health = |revisions: [i64; 2], shields: [f64; 2]| combat::Health::Squadron(crate::space::fighters::tests::squadron(vec![
        crate::space::fighters::tests::member(0, 11, 1, revisions[0], shields[0], 100.0, [1.0; 4]), crate::space::fighters::tests::member(1, 12, 1, revisions[1], shields[1], 100.0, [1.0; 4]),
    ]).unwrap());
    let snapshot = |health| combat::ActorConditionSnapshot { item_id: item, generation: 1, revision: 2, saved_revision: 0, sampled_at: 1, health, contributions: Vec::new(), loaded: Vec::new(), modules: Vec::new(), cargo: Vec::new(), cargo_view: Vec::new() };
    let mut outbox = Outbox::<()>::default();
    let first = snapshot(health([0, 0], [50.0, 25.0]));
    let saved = crate::services::combat::checkpoint_conditions_in(&tx, &mut outbox, 1, &[first], None).await.unwrap();
    assert!(saved.saved(item));
    assert_eq!(saved.saves.iter().flat_map(|save| save.saved.iter().map(|row| (row.ordinal, row.revision))).collect::<Vec<_>>(), vec![(0, 1), (1, 1)]);
    let rows = infinity_storage::dao::fighters::members::list(&tx, item, 1).await.unwrap();
    assert_eq!(rows.iter().map(|row| (row.ordinal, row.shield, row.checkpoint_revision)).collect::<Vec<_>>(), vec![(0, 0.5, 1), (1, 0.25, 1)]);
    let entry = health([0, 0], [50.0, 25.0]).squadron().unwrap().checkpoint_authority();
    let capture = |item_id, members| FactCheckpoint { batches: Vec::new(), conditions: vec![combat::squadron::DirtyConditionCapture::Squadron(combat::squadron::SquadronCapture { item_id, generation: 1, revision: 2, sampled_at: 1, members, entry: entry.clone() })] };
    let member = |ordinal, incarnation, expected, shield| combat::squadron::MemberWrite { roster_generation: 1, ordinal, incarnation, expected_revision: expected, shield, slots: [None; 3] };
    let matched = capture(item, vec![member(0, 11, 0, 0.5), member(1, 12, 0, 0.25)]);
    assert!(matched.verified_checkpoint(&tx).await.unwrap().saved(item));
    let wrong = capture(item, vec![member(0, 99, 0, 0.5), member(1, 12, 0, 0.25)]).verified_checkpoint(&tx).await.unwrap();
    assert!(!wrong.saved(item) && wrong.saves.iter().all(|save| save.saved.iter().all(|row| row.incarnation != 99)));
    assert!(!capture(item, vec![member(0, 11, 5, 0.5), member(1, 12, 0, 0.25)]).verified_checkpoint(&tx).await.unwrap().saved(item));
    assert!(!capture(item, vec![member(0, 11, 0, 0.1), member(1, 12, 0, 0.25)]).verified_checkpoint(&tx).await.unwrap().saved(item));
    let missing = capture(item, vec![member(2, 11, 0, 0.5)]).verified_checkpoint(&tx).await.unwrap();
    assert!(!missing.saved(item) && missing.saves.is_empty());
    let nested = tx.transaction().await.unwrap();
    infinity_storage::dao::fighters::members::checkpoint(&nested, &infinity_storage::dao::fighters::members::Member { squadron_id: item, roster_generation: 1, ordinal: 1, member_incarnation: 12, shield: 0.1, checkpoint_revision: 1 }).await.unwrap();
    nested.rollback().await.unwrap();
    assert!(matched.verified_checkpoint(&tx).await.unwrap().saved(item));
    let rolled_back = capture(item, vec![member(1, 12, 1, 0.1)]).verified_checkpoint(&tx).await.unwrap();
    assert!(!rolled_back.saved(item) && rolled_back.saves.is_empty());
    infinity_storage::dao::fighters::losses::settle(&tx, &infinity_storage::dao::fighters::losses::Loss { squadron_id: item, roster_generation: 1, member_incarnation: 11, ordinal: 0, settled_at: 1 }).await.unwrap();
    let fenced_proof = capture(item, vec![member(0, 11, 0, 0.5), member(1, 12, 0, 0.25)]).verified_checkpoint(&tx).await.unwrap();
    assert!(!fenced_proof.saved(item) && fenced_proof.saves.iter().all(|save| save.saved.iter().all(|row| row.incarnation != 11)));
    let stale = crate::services::combat::checkpoint_squadron_members(&tx, item, 1, &entry, &[
        crate::space::combat::squadron::MemberWrite { roster_generation: 1, ordinal: 0, incarnation: 11, expected_revision: 0, shield: 0.1, slots: [None; 3] },
        crate::space::combat::squadron::MemberWrite { roster_generation: 1, ordinal: 1, incarnation: 12, expected_revision: 0, shield: 0.1, slots: [None; 3] },
    ]).await.unwrap();
    assert!(!stale.0 && stale.1.is_empty());
    let rows = infinity_storage::dao::fighters::members::list(&tx, item, 1).await.unwrap();
    assert_eq!(rows.iter().map(|row| (row.ordinal, row.shield, row.checkpoint_revision)).collect::<Vec<_>>(), vec![(0, 0.5, 1), (1, 0.25, 1)]);
    let second = snapshot(health([1, 1], [10.0, 10.0]));
    let fenced = crate::services::combat::checkpoint_conditions_in(&tx, &mut outbox, 1, &[second], None).await.unwrap();
    assert!(!fenced.saved(item));
    assert_eq!(fenced.saves.iter().flat_map(|save| save.saved.iter().map(|row| (row.ordinal, row.revision))).collect::<Vec<_>>(), vec![(1, 2)]);
    let rows = infinity_storage::dao::fighters::members::list(&tx, item, 1).await.unwrap();
    assert_eq!(rows.iter().map(|row| (row.ordinal, row.shield, row.checkpoint_revision)).collect::<Vec<_>>(), vec![(0, 0.5, 1), (1, 0.1, 2)]);
    // A captured resource tuple is proved together with its member revision.
    let fence = infinity_storage::dao::fighters::abilities::Ability { squadron_id: item, slot: 0, incarnation: 1, revision: 0 };
    infinity_storage::dao::fighters::abilities::insert(&tx, &fence).await.unwrap();
    let state = infinity_storage::dao::fighters::abilities::MemberAbility { squadron_id: item, roster_generation: 1, member_incarnation: 12, slot: 0, remaining: Some(4), cooldown_start: None, cooldown_end: None };
    infinity_storage::dao::fighters::abilities::insert_member_states(&tx, &[state]).await.unwrap();
    let mut resource_entry = (*entry).clone();
    resource_entry.fences[0] = Some((1, 0));
    resource_entry.slots.push(crate::lua::content::fighters::Slot { slot: 0, ability_id: 1, effect_id: 1, target_mode: "untargeted".into(), charges: Some(4), rearm_seconds: None, cooldown_seconds: Some(8.0), disallow_high_sec: false, disallow_low_sec: false, allow_in_force_field: None, turret_graphic_id: None, required_skill_ids: vec![], operand_attribute_ids: vec![] });
    let mut captured = member(1, 12, 2, 0.3);
    captured.slots[0] = Some(crate::space::fighters::resources::MemberSlot { remaining: Some(2), cooldown: Some(crate::space::fighters::resources::Cooldown { started_at: 1, ends_at: 2 }) });
    let writes = [captured.clone(), member(0, 11, 0, 0.5)];
    let (complete, saved) = crate::services::combat::checkpoint_squadron_members(&tx, item, 1, &resource_entry, &writes).await.unwrap();
    assert!(!complete);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].slots, captured.slots);
    let frame = FactCheckpoint { batches: Vec::new(), conditions: vec![combat::squadron::DirtyConditionCapture::Squadron(combat::squadron::SquadronCapture {
        item_id: item, generation: 1, revision: 3, sampled_at: 1, members: vec![captured.clone()], entry: std::sync::Arc::new(resource_entry.clone()),
    })] };
    assert!(frame.verified_checkpoint(&tx).await.unwrap().saved(item));
    let repeated = crate::services::combat::checkpoint_squadron_members(&tx, item, 1, &resource_entry, &[captured.clone()]).await.unwrap();
    assert!(repeated.0);
    assert_eq!(repeated.1[0].revision, 3);
    captured.slots[0].as_mut().unwrap().remaining = Some(1);
    let mismatch = FactCheckpoint { batches: Vec::new(), conditions: vec![combat::squadron::DirtyConditionCapture::Squadron(combat::squadron::SquadronCapture {
        item_id: item, generation: 1, revision: 3, sampled_at: 1, members: vec![captured], entry: std::sync::Arc::new(resource_entry),
    })] };
    assert!(!mismatch.verified_checkpoint(&tx).await.unwrap().saved(item));
    infinity_storage::dao::fighters::bind(&tx, item, 0, None, None, 1, "INSPACE").await.unwrap().unwrap();
    assert!(frame.verified_checkpoint(&tx).await.unwrap().saved(item));
    infinity_storage::dao::fighters::abilities::advance(&tx, &fence).await.unwrap().unwrap();
    assert!(!frame.verified_checkpoint(&tx).await.unwrap().saved(item));
    tx.rollback().await.unwrap();
}

#[cfg(feature = "tests-space")] #[test]
fn squadron_snapshot_refuses_single_transfer() {
    crate::tests::init_config();
    let mut system = System::default();
    system.add_persistent_ship(crate::space::Ball {
        id: 5, type_id: 1, owner_id: 1, corp_id: 1, alliance_id: -1, char_id: None, signature_radius: None, mode: crate::space::MODE_STOP, radius: 1.0, mass: 1e6, max_vel: 100.0, agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3], goto: [0.0; 3], follow_id: 0, old_pos: [0.0; 3], old_vel: [0.0; 3], segment_acceleration: None, follow_range: 0.0, free: true, global: false, massive: true, interactive: false, warp: crate::space::WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new(),
    });
    let generation = system.persistent_generation(5).unwrap();
    let health = combat::Health::Squadron(crate::space::fighters::tests::squadron(vec![crate::space::fighters::tests::member(
        0, 11, 1, 0, 50.0, 100.0, [1.0; 4],
    )]).unwrap());
    let snapshot = combat::ActorConditionSnapshot { item_id: 5, generation, revision: 2, saved_revision: 0, sampled_at: 1, health, contributions: Vec::new(), loaded: Vec::new(), modules: Vec::new(), cargo: Vec::new(), cargo_view: Vec::new() };
    let fit = crate::services::fit::Fit::for_space_type(std::sync::Arc::new(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new());
    assert!(!system.transfer_combat_state(5, generation, snapshot, fit, infinity_dogma::Key::Ship, crate::space::combat::cargo::TransferSource::Captured));
    assert!(system.combat_condition_snapshot(5).is_none());
}
