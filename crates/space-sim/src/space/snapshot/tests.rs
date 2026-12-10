use infinity_core::time::{seconds_to_ms, now_ms};
use super::*;
use std::future::Future;
mod drone;

fn changed(s: &System) -> Vec<Position> {
    s.pilots().filter_map(|ball| {
        let &(generation, previous) = s.snapshot_positions.get(&ball.id)?;
        (ball.pos != previous).then_some(Position { id: ball.id, generation, pos: ball.pos })
    }).collect()
}

fn ball(id: i64, pilot: Option<i64>, x: f64) -> Ball {
    Ball {
        id, type_id: 1, owner_id: 1, corp_id: 1, alliance_id: -1,
        char_id: pilot, signature_radius: None, mode: MODE_STOP, radius: 1.0,
        mass: 1e6, max_vel: 100.0, agility: 1.0, speed_fraction: 0.0,
        pos: [x, 0.0, 0.0], vel: [0.0; 3], goto: [0.0; 3], follow_id: 0,
        old_pos: [x, 0.0, 0.0], old_vel: [0.0; 3], segment_acceleration: None,
        follow_range: 0.0, free: true, global: false, massive: true, interactive: pilot.is_some(), warp: crate::space::WarpState::default(),
        last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim: Vec::new(),
    }
}

#[test]
fn candidates_only_include_changed_pilot_ids_and_generations() {
    crate::tests::init_config();
    let mut s = System::default();
    s.insert(ball(1, Some(10), 0.0));
    s.insert(ball(2, Some(20), 0.0));
    s.insert(ball(3, None, 0.0));
    assert!(candidates(&s).next().is_none());
    s.command(1, |b, _, _| { b.pos[0] = 5.0; Vec::new() });
    s.command(3, |b, _, _| { b.pos[0] = 5.0; Vec::new() });
    s.tick(1000);
    let generation = s.snapshot_positions[&1].0;
    assert_eq!(candidates(&s).collect::<Vec<_>>(), vec![(1, generation)]);
}

#[test]
fn changed_pilots_retry_conflicts_and_acknowledge_only_written_positions() {
    crate::tests::init_config();
    let mut s = System::default();
    s.insert(ball(1, Some(10), 0.0));
    s.insert(ball(2, Some(20), 0.0));
    s.insert(ball(3, None, 0.0));
    assert!(changed(&s).is_empty());
    for id in 1..=3 {
        s.command(id, |b, _, _| { b.pos[0] = 5.0; Vec::new() });
    }
    s.tick(1000);
    let positions = changed(&s);
    assert_eq!(positions.len(), 2);
    acknowledge(&mut s, positions, &[1].into_iter().collect());
    let remaining = changed(&s);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, 2);
    acknowledge(&mut s, remaining, &[2].into_iter().collect());
    assert!(changed(&s).is_empty());
}

#[test]
fn old_acknowledgement_cannot_mark_reinserted_ship_written() {
    crate::tests::init_config();
    let mut s = System::default();
    s.insert(ball(1, Some(10), 0.0));
    s.command(1, |b, _, _| { b.pos[0] = 5.0; Vec::new() });
    s.tick(1000);
    let old = changed(&s);
    s.take(1);
    s.insert(ball(1, Some(10), 0.0));
    s.command(1, |b, _, _| { b.pos[0] = 5.0; Vec::new() });
    s.tick(2000);
    acknowledge(&mut s, old, &[1].into_iter().collect());
    assert_eq!(changed(&s).len(), 1);
}

#[test]
fn free_hull_stale_acknowledgement_does_not_clear_replacement() {
    crate::tests::init_config();
    let mut s = System::default();
    s.add_persistent_ship(ball(1, None, 0.0));
    assert_eq!(s.persistent_balls().count(), 1);
    s.command(1, |b, _, _| { b.pos[0] = 5.0; Vec::new() });
    s.tick(1000);
    let generation = s.persistent_generation(1).unwrap();
    let old = vec![Position { id: 1, generation, pos: [5.0, 0.0, 0.0] }];
    s.take(1);
    s.add_persistent_ship(ball(1, None, 0.0));
    s.command(1, |b, _, _| { b.pos[0] = 5.0; Vec::new() });
    s.tick(2000);
    acknowledge(&mut s, old, &[1].into_iter().collect());
    assert_eq!(candidates(&s).collect::<Vec<_>>(), vec![(1, s.persistent_generation(1).unwrap())]);
}

#[test]
fn no_pilots_keep_cold_skip_and_no_deadline() {
    crate::tests::init_config();
    let mut s = System::default();
    s.insert(ball(1, None, 0.0));
    s.tick(seconds_to_ms(infinity_config::game().space.position_snapshot_secs as f64) as i64);
    assert!(s.is_cold(true));
    assert_eq!(s.snapshot_due, 0);
    assert!(changed(&s).is_empty());
}

#[test]
fn snapshot_deadline_follows_config_and_resets_when_pilots_leave() {
    crate::tests::init_config();
    let mut s = System::default();
    let interval = seconds_to_ms(infinity_config::game().space.position_snapshot_secs as f64) as i64;
    s.insert(ball(1, Some(10), 0.0));
    assert_eq!(s.snapshot_due, interval);
    s.tick(interval - 1);
    assert_eq!(s.snapshot_due, interval);
    s.tick(interval);
    assert_eq!(s.snapshot_due, interval * 2);
    s.take(1);
    s.tick(interval + 1);
    assert_eq!(s.snapshot_due, 0);
}

#[test]
fn candidates_follow_boundary_motion_not_mailbox_time() {
    crate::tests::init_config();
    let mut s = System::default();
    s.insert(ball(1, Some(10), 0.0));
    s.command(1, |b, _, _| {
        b.goto_direction([1.0, 0.0, 0.0]);
        b.speed_fraction = 1.0;
        Vec::new()
    });
    s.tick(999);
    assert!(candidates(&s).next().is_none());
    s.tick(1000);
    let positions = changed(&s);
    assert_eq!(positions.len(), 1);
    assert!(positions[0].pos[0] > 0.0);
    assert_eq!(positions[0].pos, s.ball(1).unwrap().pos);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn stationary_condition_and_moving_position_keep_independent_acknowledgements() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let ty = sde.types.iter().find(|ty| {
        if ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP) { return false; }
        let fit = crate::services::fit::Fit::for_space_type(sde.clone(), ty.type_id, Vec::new());
        let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, infinity_dogma::Key::Ship);
        stats.max.iter().all(|v| v.is_finite() && *v > 10.0)
            && stats.resonance[0][0].is_finite() && stats.resonance[0][0] > 0.0
    }).unwrap().type_id;
    let fit = crate::services::fit::Fit::for_space_type(sde.clone(), ty, Vec::new());
    let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, infinity_dogma::Key::Ship);
    let mut s = System::new(1, Arc::default(), 0);
    s.insert(Ball { type_id: ty, ..ball(1, Some(10), 0.0) });
    s.install_condition(1, crate::services::combat::groups_health::Condition {
        now: stats.max, stats, shield_at: infinity_core::time::filetime_now(),
    }, fit);
    assert!(s.set_condition_fraction_mask(1, 1, 0.9));
    let at = s.combat_fact_time();
    let capture = s.capture_dirty_condition(1, true, at).unwrap();
    assert!(changed(&s).is_empty(), "stationary damage remains a checkpoint candidate");
    s.command(1, |b, _, _| { b.pos[0] = 5.0; Vec::new() });
    s.tick(1000);
    let positions = changed(&s);
    assert_eq!(positions.len(), 1);
    assert!(s.set_condition_fraction_mask(1, 1, 0.8));
    acknowledge(&mut s, positions, &[1].into_iter().collect());
    let single = capture.single().unwrap();
    assert!(!s.acknowledge_condition(1, single.generation, single.revision));
    let at = s.combat_fact_time();
    assert!(s.capture_dirty_condition(1, true, at).is_some());
    assert!(changed(&s).is_empty());
    let generation = crate::space::targeting::next_generation();
    let source = s.prepare_combat_source(1, Some(2), Some(3), None,
        infinity_service::facts::FactOrigin::Natural, generation, 1, 1, |_| true).unwrap();
    let damage = crate::services::combat::damage::DamageSource { facts: Some(source), ..Default::default() };
    assert!(s.apply_damage(1, [1.0, 0.0, 0.0, 0.0], damage, false).unwrap().unwrap().dealt > 0.0);
    s.finish_combat_attempt(&source);
    s.retire_combat_source(generation).unwrap();
    let transition = s.begin_condition_transitions(&[1]).unwrap();
    let frame = transition.facts.as_ref().expect("accepted damage sealed with transition");
    assert!(frame.events().any(|captured| matches!(captured.event, crate::lua::events::GameEvent::DamageApplied { .. })));
    assert!(frame.condition_rows().any(|row| row.0 == 1));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn dying_checkpoint_saves_prelethal_dirty_condition() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let ty = sde.types.iter().find(|ty| {
        if ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP) { return false; }
        let fit = crate::services::fit::Fit::for_space_type(sde.clone(), ty.type_id, Vec::new());
        let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, infinity_dogma::Key::Ship);
        stats.max.iter().all(|v| v.is_finite() && *v > 10.0)
    }).unwrap().type_id;
    let fit = crate::services::fit::Fit::for_space_type(sde, ty, Vec::new());
    let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, infinity_dogma::Key::Ship);
    let mut system = System::default();
    system.insert(Ball { type_id: ty, ..ball(1, Some(10), 0.0) });
    system.install_condition(1, crate::services::combat::groups_health::Condition {
        now: stats.max, stats, shield_at: infinity_core::time::filetime_now(),
    }, fit);
    assert!(system.set_condition_fraction_mask(1, 2, 0.75));
    let before = system.combat_condition_snapshot(1).unwrap();
    let generation = crate::space::targeting::next_generation();
    let source = system.prepare_combat_source(1, None, None, None,
        infinity_service::facts::FactOrigin::Natural, generation, 1, 1, |_| true).unwrap();
    let damage = crate::services::combat::damage::DamageSource {
        attacker_id: source.actual_actor_character, attacker_ball_id: Some(source.entity.item_id),
        source_ship_id: source.context.ship_id, source_ship_type: source.context.ship_type_id,
        facts: Some(source), force_origin: Some(source.context.origin), ..Default::default()
    };
    assert!(system.apply_damage(1, [0.0; 4], damage, true).unwrap().unwrap().first_lethal.is_some());
    system.finish_combat_attempt(&source);
    system.retire_combat_source(generation).unwrap();
    let at = system.combat_fact_time();
    let captured = system.capture_dirty_condition(1, true, at).unwrap().single().unwrap().clone();
    assert_eq!(captured.revision, before.revision);
    let before_condition = before.single().unwrap();
    assert_eq!(captured.armor_damage, before_condition.stats.max[1] - before_condition.now[1]);
    assert_eq!(captured.hull_damage, before_condition.stats.max[2] - before_condition.now[2]);
    assert!(!system.acknowledge_condition(1, captured.generation, captured.revision));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn periodic_checkpoint_opts_in_but_final_flush_does_not() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let baseline: String = db.query_one("SELECT current_setting('synchronous_commit') AS sc", &[]).await.unwrap().get("sc");
    assert_ne!(baseline, "off");
    let system_id = 910_001_i64;
    let item: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton, x, y, z) VALUES (1, 1, $1, 0, 1, true, 0, 0, 0) RETURNING item_id", &[&system_id]).await.unwrap().get("item_id");
    let name = format!("snapshot_commit_mode_{item}");
    db.execute(&format!("CREATE FUNCTION game.{name}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.item_id = {item} THEN NEW.custom_info := current_setting('synchronous_commit'); END IF; RETURN NEW; END $$"), &[]).await.unwrap();
    let created = db.execute(&format!("CREATE TRIGGER {name} BEFORE UPDATE OF x, y, z ON game.items FOR EACH ROW WHEN (OLD.item_id = {item}) EXECUTE FUNCTION game.{name}()"), &[]).await;
    let mut body = std::pin::pin!(async {
        created?;
        let started = now_ms();
        let mut system = System::new(system_id, Arc::default(), started);
        system.add_persistent_ship(ball(item, None, 0.0));
        system.snapshot_due = i64::MAX;
        let systems = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let handle = actor::start(system, system_id, Arc::downgrade(&systems), db.clone());
        systems.lock().unwrap().insert(system_id, handle.clone());
        handle.with(move |s| { s.command(item, |b, _, _| { b.pos[0] = 5.0; Vec::new() }); s.tick(s.now_ms() + 1000); schedule(s); }).await.unwrap();
        let _gate = handle.gate.lock().await;
        let row = db.query_one("SELECT x, custom_info FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
        assert_eq!((row.get::<_, f64>("x"), row.get::<_, Option<String>>("custom_info").as_deref()), (5.0, Some("off")));
        drop(_gate);
        handle.with(move |s| { s.snapshot_due = i64::MAX; s.command(item, |b, _, _| { b.pos[0] = 9.0; Vec::new() }); s.tick(s.now_ms() + 1000); }).await.unwrap();
        assert_eq!(flush(handle.clone(), db.clone()).await.unwrap(), 1);
        let row = db.query_one("SELECT x, custom_info FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
        assert_eq!((row.get::<_, f64>("x"), row.get::<_, Option<String>>("custom_info").as_deref()), (9.0, Some(baseline.as_str())));
        assert_eq!(flush(handle, db.clone()).await.unwrap(), 0);
        let row = db.query_one("SELECT x, custom_info FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
        assert_eq!((row.get::<_, f64>("x"), row.get::<_, Option<String>>("custom_info").as_deref()), (9.0, Some(baseline.as_str())));
        Ok::<(), anyhow::Error>(())
    });
    let outcome = std::future::poll_fn(|cx| match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body.as_mut().poll(cx))) {
        Ok(std::task::Poll::Ready(value)) => std::task::Poll::Ready(Ok(value)),
        Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
        Err(panic) => std::task::Poll::Ready(Err(panic)),
    }).await;
    let _ = db.execute(&format!("DROP TRIGGER IF EXISTS {name} ON game.items"), &[]).await;
    let _ = db.execute(&format!("DROP FUNCTION IF EXISTS game.{name}()"), &[]).await;
    let _ = db.execute("DELETE FROM game.items WHERE item_id=$1", &[&item]).await;
    match outcome { Ok(result) => result.unwrap(), Err(panic) => std::panic::resume_unwind(panic) }
}

fn loaded_system(quantity: i64) -> System {
    crate::tests::init_config();
    let fit = crate::services::fit::Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, vec![]);
    let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, infinity_dogma::Key::Ship);
    let mut system = System::default();
    system.install_condition(7, crate::services::combat::groups_health::Condition {
        now: stats.max, stats, shield_at: infinity_core::time::filetime_now() }, fit);
    let membership = system.combat_membership_generation(7).unwrap();
    assert!(system.publish_loaded_absolute(7, membership, vec![crate::space::combat::loaded::LoadedSeed {
        module: 11, flag: 27, type_id: Some(9), quantity, pending: false, binding_owner: None }]));
    system
}

#[test]
fn compare_value_clear_keeps_moved_absolute_dirty() {
    let mut system = loaded_system(8);
    let permit = system.hold_loaded_use(7, 11).unwrap();
    assert_eq!(system.consume_loaded(permit), Some((9, 7)));
    let captured = system.capture_dirty_loaded(&[]);
    let permit = system.hold_loaded_use(7, 11).unwrap();
    assert_eq!(system.consume_loaded(permit), Some((9, 6)));
    system.clear_saved_loaded(&captured);
    assert_eq!(system.capture_dirty_loaded(&[]).len(), 1, "a moved value is never cleared");
    let captured = system.capture_dirty_loaded(&[]);
    system.clear_saved_loaded(&captured);
    assert!(system.capture_dirty_loaded(&[]).is_empty());
}

#[test]
fn cancelled_flush_rewrites_the_same_absolute() {
    let mut system = loaded_system(8);
    let permit = system.hold_loaded_use(7, 11).unwrap();
    assert_eq!(system.consume_loaded(permit), Some((9, 7)));
    let first = system.capture_dirty_loaded(&[]);
    let second = system.capture_dirty_loaded(&[]);
    assert_eq!(second.len(), 1);
    assert_eq!((first[0].quantity, second[0].quantity), (7, 7), "unknown results replay absolute, never debit twice");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn loaded_flush_writes_absolute_and_reseeds_zero_match() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let ty = sde.types.iter().find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_SHIP)).unwrap().type_id;
    let system_id = 910_002_i64;
    let ship: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton, x, y, z) VALUES (1, 1, $1, 0, 1, true, 0, 0, 0) RETURNING item_id", &[&system_id]).await.unwrap().get("item_id");
    let module: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES (1, 1, $1, 27, 1, true) RETURNING item_id", &[&ship]).await.unwrap().get("item_id");
    db.execute("INSERT INTO game.module_charges (ship_id, flag_id, type_id, quantity) VALUES ($1, 27, 9, 5)", &[&ship]).await.unwrap();
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    world.system(system_id).await.unwrap();
    world.with(system_id, move |s| {
        let fit = crate::services::fit::Fit::for_space_type(sde.clone(), ty, vec![]);
        let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, infinity_dogma::Key::Ship);
        s.install_condition(ship, crate::services::combat::groups_health::Condition {
            now: stats.max, stats, shield_at: infinity_core::time::filetime_now() }, fit);
        let membership = s.combat_membership_generation(ship).unwrap();
        s.publish_loaded_absolute(ship, membership, vec![crate::space::combat::loaded::LoadedSeed {
            module, flag: 27, type_id: Some(9), quantity: 8, pending: false, binding_owner: None }]);
        let permit = s.hold_loaded_use(ship, module).unwrap();
        s.consume_loaded(permit);
    }).await.unwrap();
    world.flush_positions().await.unwrap();
    assert_eq!(infinity_storage::dao::items::charges::loaded(&db, ship, 27).await.unwrap().unwrap().quantity, 7);
    world.flush_positions().await.unwrap();
    assert_eq!(infinity_storage::dao::items::charges::loaded(&db, ship, 27).await.unwrap().unwrap().quantity, 7, "clean slots write nothing");
    // 0-match: the durable row's type no longer matches the captured absolute.
    world.with(system_id, move |s| {
        let membership = s.combat_membership_generation(ship).unwrap();
        s.publish_loaded_absolute(ship, membership, vec![crate::space::combat::loaded::LoadedSeed {
            module, flag: 27, type_id: Some(10), quantity: 3, pending: false, binding_owner: None }]);
        let permit = s.hold_loaded_use(ship, module).unwrap();
        s.consume_loaded(permit);
    }).await.unwrap();
    world.flush_positions().await.unwrap();
    let view = world.with(system_id, move |s| s.loaded_effective(ship, module)).await.flatten();
    let durable = infinity_storage::dao::items::charges::loaded(&db, ship, 27).await.unwrap().unwrap();
    assert_eq!((durable.type_id, durable.quantity), (9, 7), "0-match flush leaves the durable row untouched");
    let effective = view.map(|v| (v.1, v.2));
    assert_ne!(effective, Some((10, 2)), "stale captured absolute must not survive reseed");
    assert_eq!(effective, Some((durable.type_id, durable.quantity)), "unmatched rows reseed to durable truth");
    db.execute("DELETE FROM game.module_charges WHERE ship_id = $1", &[&ship]).await.unwrap();
    db.execute("DELETE FROM game.items WHERE item_id = ANY($1)", &[&&[ship, module][..]]).await.unwrap();
}

fn bounty_call_err(e: infinity_service::call::CallError) -> anyhow::Error {
    match e {
        infinity_service::call::CallError::Internal(e) => e,
        infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!(msg),
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn bounty_only_snapshot_is_durable_and_stale_capture_cannot_resurrect() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let system_id = 910_002_i64;
    let seq: i64 = db.query_one("SELECT nextval('game.accounts_user_id_seq') AS id", &[]).await.unwrap().get("id");
    let account = infinity_storage::dao::accounts::authentication::register(&db, &format!("bounty-snap-{seq}"), b"f", 0, 0).await.unwrap().user_id;
    let owner: i64 = db.query_one("INSERT INTO game.characters(user_id,name,race_id,bloodline_id,gender_id,corporation_id) VALUES ($1,$2,1,1,1,1) RETURNING character_id", &[&account, &format!("bounty-snap-{seq}")]).await.unwrap().get("character_id");
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    world.system(system_id).await.unwrap();
    // A bounty-only dirty actor still reaches the snapshot writer.
    world.with(system_id, move |s| s.add_npc_bounty(owner, 42, infinity_core::isk::IskAmount::from_cents(1234).unwrap(), crate::npc_security::FrozenMultiplier::new(1.0).unwrap(), infinity_core::time::filetime_now())).await.unwrap().unwrap();
    world.flush_positions().await.unwrap();
    let rows = crate::dao::npc_bounties::for_character(&db, owner).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].system_id, rows[0].kill_count, rows[0].legacy_kill_count, rows[0].security_gain, rows[0].amount), (system_id, 1, 0, crate::npc_security::SecurityGain::for_kill(infinity_config::game().crimewatch.security_gain_npc_kill, crate::npc_security::FrozenMultiplier::new(1.0).unwrap()), infinity_core::isk::IskAmount::from_cents(1234).unwrap()));
    let job_id = format!("npc-bounty:{}:{}", owner, rows[0].batch.started_at);
    assert_eq!(db.query_one("SELECT kind FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap().get::<_, String>("kind"), "npc.bounty.payout");
    // The same writer covers the next kill; nothing accumulates.
    world.with(system_id, move |s| s.add_npc_bounty(owner, 42, infinity_core::isk::IskAmount::from_cents(5).unwrap(), crate::npc_security::FrozenMultiplier::new(1.0).unwrap(), infinity_core::time::filetime_now())).await.unwrap().unwrap();
    world.flush_positions().await.unwrap();
    assert_eq!(crate::dao::npc_bounties::for_character(&db, owner).await.unwrap()[0].kill_count, 2);
    // A stale writer kept from before the payout must be refused afterward and
    // must never resurrect a paid row.
    let stale = world.with(system_id, move |s| s.capture_npc_bounties_final(owner)).await.unwrap().unwrap().unwrap();
    crate::services::bounty::npc::settle_due(&db, &world, (owner, rows[0].batch.started_at), i64::MAX / 2).await.unwrap();
    assert!(crate::dao::npc_bounties::for_character(&db, owner).await.unwrap().is_empty());
    let refused = db.transaction(|tx, _: &mut ()| {
        let stale = stale.clone();
        Box::pin(async move { stale.write_in(tx).await.map_err(|e| infinity_storage::Error::Progress(bounty_call_err(e))) })
    }, |value, ()| async move { Ok(value) }).await;
    assert!(refused.is_err());
    assert!(crate::dao::npc_bounties::for_character(&db, owner).await.unwrap().is_empty(), "stale writer resurrected a paid row");
    assert_eq!(crate::services::bounty::npc::resolve_receipt(&db, &stale).await.unwrap(), crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged);
    db.execute("DELETE FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap();
    db.execute("DELETE FROM game.wallet_journal WHERE account_id IN (SELECT account_id FROM game.wallet_accounts WHERE owner_id=ANY($1))", &[&&[owner][..]]).await.unwrap();
    db.execute("DELETE FROM game.wallet_accounts WHERE owner_id=ANY($1)", &[&&[owner][..]]).await.unwrap();
    db.execute("DELETE FROM game.characters WHERE character_id=$1", &[&owner]).await.unwrap();
    db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&account]).await.unwrap();
}

async fn relocate_legal(fixture: &mut crate::services::drones::tests::fixture::Fixture) {
    fixture.relocate_legal().await;
}

async fn native_drop_root() -> (crate::services::drones::tests::fixture::Fixture, i64) {
    use infinity_core::consts::{GROUP_SOLAR_SYSTEM, FLAG_CARGO};
    let mut fixture = crate::services::drones::tests::fixture::Fixture::real_system().await;
    relocate_legal(&mut fixture).await;
    let disruptor = fixture.sde.types.iter().find(|ty| fixture.sde.space_components.decay(ty.type_id).is_some()).expect("published mobile disruptor").type_id;
    let (owner, ship_id, system) = (fixture.owner, fixture.ship, fixture.system);
    fixture.db.execute("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,$4,1,true)", &[&disruptor, &owner, &ship_id, &FLAG_CARGO]).await.unwrap();
    let id: i64 = fixture.db.query_one("SELECT item_id FROM game.items WHERE owner_id=$1 AND type_id=$2 AND flag_id=$3", &[&owner, &disruptor, &FLAG_CARGO]).await.unwrap().get("item_id");
    let kwargs = Value::None;
    let params = Value::tuple([Value::Int(system), Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
    let call = infinity_service::call::Call { request: None, service: "ship", method: "Drop", args: &[Value::list([Value::tuple([Value::Int(id), Value::Int(1)])]), Value::None, Value::Int(0)], kwargs: &kwargs, bound: true, bind_params: Some(&params) };
    let value = crate::services::ship::dispatch(&mut fixture.client, &call).await.unwrap().unwrap();
    let Value::Dict(rows) = value else { panic!("native drop result") };
    let Value::List(dropped) = &rows[0].1 else { panic!("native drop result") };
    let item = dropped[0].as_int().unwrap();
    assert!(infinity_storage::dao::items::space_items::get(&fixture.db, item).await.unwrap().is_some());
    (fixture, item)
}

async fn finish(fixture: crate::services::drones::tests::fixture::Fixture, item: i64) {
    let deployment = infinity_storage::dao::items::space_items::get(&fixture.db, item).await.unwrap().unwrap().deployment_id;
    fixture.world.with(fixture.system, move |system| system.retire_deployable(item, deployment)).await.unwrap();
    fixture.db.execute("DELETE FROM game.space_item_state WHERE item_id=$1 AND deployment_id=$2", &[&item, &deployment]).await.unwrap();
    fixture.cleanup().await;
}
struct StoredRoot {
    x: f64, y: f64, z: f64, shield: f64, armor: f64, hull: f64, shield_at: i64,
    deployment_id: i64, lifecycle_revision: i64, epoch: i64, pending: Option<serde_json::Value>,
}

async fn stored_root(db: &Db, item: i64) -> StoredRoot {
    let position = db.query_one("SELECT x, y, z FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
    let attributes = db.query(
        "SELECT attribute_id, value, updated_at FROM game.item_attributes WHERE item_id=$1 AND attribute_id=ANY($2)",
        &[&item, &&[infinity_core::consts::dogma::ATTR_SHIELD_CHARGE, infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE, infinity_core::consts::dogma::ATTR_HULL_DAMAGE][..]],
    ).await.unwrap();
    let attribute = |id: i32| attributes.iter().find(|row| row.get::<_, i32>("attribute_id") == id).unwrap();
    let shield = attribute(infinity_core::consts::dogma::ATTR_SHIELD_CHARGE);
    let armor = attribute(infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE);
    let hull = attribute(infinity_core::consts::dogma::ATTR_HULL_DAMAGE);
    let row = infinity_storage::dao::items::space_items::get(db, item).await.unwrap().unwrap();
    StoredRoot {
        x: position.get("x"), y: position.get("y"), z: position.get("z"),
        shield: shield.get("value"), armor: armor.get("value"), hull: hull.get("value"), shield_at: shield.get("updated_at"),
        deployment_id: row.deployment_id, lifecycle_revision: row.revision, epoch: row.terminal_epoch, pending: row.pending_terminal,
    }
}

fn same_health(stored: &StoredRoot, shield: f64, armor: f64, hull: f64, at: i64) {
    assert!((stored.shield - shield).abs() < 0.001 && (stored.armor - armor).abs() < 0.001 && (stored.hull - hull).abs() < 0.001);
    assert_eq!(stored.shield_at, at);
}

fn same_position(stored: &StoredRoot, position: [f64; 3]) {
    assert!((stored.x - position[0]).abs() < 1.0 && (stored.y - position[1]).abs() < 1.0 && (stored.z - position[2]).abs() < 1.0);
}


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn dropped_deployable_joint_checkpoint_acknowledges_exact_identity() {
    let (fixture, item) = native_drop_root().await;
    let before = fixture.world.with(fixture.system, move |system| {
        let record = system.actor_combat.get(&item).expect("canonical seed");
        assert!(matches!(record.phase, combat::CombatPhase::Live));
        let condition = record.health.single().expect("ordinary deployable");
        (condition.now[0], condition.stats.max[1] - condition.now[1], condition.stats.max[2] - condition.now[2])
    }).await.unwrap();
    fixture.world.with(fixture.system, move |system| {
        system.command(item, |ball, _, _| { ball.pos[0] += 25.0; ball.pos[1] += 7.0; ball.pos[2] -= 4.0; Vec::new() });
        system.tick(system.now_ms() + 1000);
        assert!(system.set_condition_fraction_mask(item, 0b111, 0.8));
    }).await.unwrap();
    let handle = fixture.world.running(fixture.system).unwrap();
    let _gate = handle.gate.clone().lock_owned().await;
    let batch = capture_snapshot(&handle, &fixture.db).await.unwrap();
    let root = batch.deployables.iter().find(|root| root.item_id == item).expect("captured root").clone();
    assert!(root.sampled_at > 0 && !root.position_version.is_empty());
    assert!((root.shield - before.0).abs() > 0.001 || (root.armor_damage - before.1).abs() > 0.001 || (root.hull_damage - before.2).abs() > 0.001);
    let written = persist_snapshot(&fixture.db, &batch, crate::db::transaction::CommitMode::Default).await.unwrap();
    assert_eq!(written.3.iter().filter(|row| row.item_id == item).count(), 1);
    assert!(written.0.iter().all(|id| *id != item) && written.1.iter().all(|id| *id != item));
    let saved_row = written.3.iter().find(|row| row.item_id == item).unwrap();
    assert_eq!((saved_row.deployment_id, saved_row.membership_generation, saved_row.lifecycle_revision, saved_row.condition_revision, saved_row.epoch, saved_row.position_version.as_str(), saved_row.position), (root.deployment_id, root.membership_generation, root.current.revision, root.current_condition_revision, root.epoch, root.position_version.as_str(), root.position));
    let persisted = stored_root(&fixture.db, item).await;
    same_position(&persisted, root.position);
    same_health(&persisted, root.shield, root.armor_damage, root.hull_damage, root.sampled_at);
    assert!(persisted.pending.is_none() && persisted.deployment_id == root.deployment_id && persisted.lifecycle_revision == root.saved.revision && persisted.epoch == root.epoch);
    acknowledge_snapshot(&handle, batch, written).await.unwrap();
    let acknowledged = fixture.world.with(fixture.system, move |system| {
        let record = system.actor_combat.get(&item).expect("live membership");
        let row = system.deployable(item).expect("deployment");
        let baseline = system.snapshot_positions.get(&item).copied().expect("position baseline");
        assert!(matches!(record.phase, combat::CombatPhase::Live));
        (record.membership_generation, record.revision, record.saved_revision, row.deployment_id, row.current.revision, row.saved.revision, row.epoch, baseline)
    }).await.unwrap();
    assert_eq!(acknowledged, (root.membership_generation, root.current_condition_revision, root.current_condition_revision, root.deployment_id, root.current.revision, root.current.revision, root.epoch, (root.position_generation, root.position)));
    drop(_gate);
    fixture.world.with(fixture.system, move |system| { system.command(item, |ball, _, _| { ball.pos[0] += 5.0; Vec::new() }); system.tick(system.now_ms() + 1000); }).await.unwrap();
    fixture.world.flush_positions().await.unwrap();
    let flushed = stored_root(&fixture.db, item).await;
    assert!((flushed.x - (root.position[0] + 5.0)).abs() < 1.0 && (flushed.y - root.position[1]).abs() < 1.0 && (flushed.z - root.position[2]).abs() < 1.0);
    assert!(flushed.shield_at >= root.sampled_at);
    let dt = (flushed.shield_at - root.sampled_at) as f64 / infinity_core::consts::FILETIME_SECOND as f64;
    let expected_shield = fixture.world.with(fixture.system, move |system| {
        let condition = system.actor_combat.get(&item).expect("live after flush").health.single().expect("ordinary deployable");
        crate::services::combat::groups_health::recharge(root.shield, condition.stats.max[0], condition.stats.shield_tau_ms, dt)
    }).await.unwrap();
    same_health(&flushed, expected_shield, root.armor_damage, root.hull_damage, flushed.shield_at);
    let handle = fixture.world.running(fixture.system).unwrap();
    let _gate = handle.gate.clone().lock_owned().await;
    let after_flush = fixture.world.with(fixture.system, move |system| {
        let record = system.actor_combat.get(&item).expect("live after flush");
        let row = system.deployable(item).expect("deployment after flush");
        let baseline = system.snapshot_positions.get(&item).copied().expect("baseline after flush");
        assert!(matches!(record.phase, combat::CombatPhase::Live));
        (record.membership_generation, record.revision, record.saved_revision, row.deployment_id, row.current.revision, row.saved.revision, row.epoch, baseline.0, baseline.1)
    }).await.unwrap();
    assert_eq!(after_flush, (root.membership_generation, root.current_condition_revision, root.current_condition_revision, root.deployment_id, root.current.revision, root.current.revision, root.epoch, root.position_generation, [flushed.x, flushed.y, flushed.z]));
    drop(_gate);
    finish(fixture, item).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn stale_pending_capture_writes_neither_half() {
    let (fixture, item) = native_drop_root().await;
    fixture.world.with(fixture.system, move |system| {
        system.command(item, |ball, _, _| { ball.pos[0] += 30.0; ball.pos[1] += 6.0; ball.pos[2] -= 3.0; Vec::new() });
        system.tick(system.now_ms() + 1000);
        assert!(system.set_condition_fraction_mask(item, 0b111, 0.75));
    }).await.unwrap();
    let handle = fixture.world.running(fixture.system).unwrap();
    let _gate = handle.gate.clone().lock_owned().await;
    let first = capture_snapshot(&handle, &fixture.db).await.unwrap();
    let captured_a = first.deployables.iter().find(|root| root.item_id == item).expect("captured A").clone();
    let written_a = persist_snapshot(&fixture.db, &first, crate::db::transaction::CommitMode::Default).await.unwrap();
    assert_eq!(written_a.3.iter().filter(|row| row.item_id == item).count(), 1);
    assert!(written_a.0.iter().all(|id| *id != item) && written_a.1.iter().all(|id| *id != item));
    let baseline = stored_root(&fixture.db, item).await;
    same_position(&baseline, captured_a.position);
    same_health(&baseline, captured_a.shield, captured_a.armor_damage, captured_a.hull_damage, captured_a.sampled_at);
    assert!(baseline.pending.is_none());
    fixture.world.with(fixture.system, move |system| { system.command(item, |ball, _, _| { ball.pos[0] += 10.0; ball.pos[1] += 2.0; ball.pos[2] -= 1.0; Vec::new() }); system.tick(system.now_ms() + 1000); assert!(system.set_condition_fraction_mask(item, 0b111, 0.65)); }).await.unwrap();
    let candidate_b = capture_snapshot(&handle, &fixture.db).await.unwrap();
    assert!(candidate_b.deployables.iter().any(|root| root.item_id == item));
    let pending = serde_json::json!({"format_version": 1, "kind": "stale"});
    let pending_text = pending.to_string();
    fixture.db.execute("UPDATE game.space_item_state SET pending_terminal=$2::text::jsonb WHERE item_id=$1", &[&item, &pending_text]).await.unwrap();
    let before_c = fixture.world.with(fixture.system, move |system| {
        system.command(item, |ball, _, _| { ball.pos[0] += 10.0; ball.pos[1] += 3.0; ball.pos[2] += 2.0; Vec::new() });
        system.tick(system.now_ms() + 1000);
        assert!(system.set_condition_fraction_mask(item, 0b111, 0.55));
        let record = system.actor_combat.get(&item).expect("live C");
        let row = system.deployable(item).expect("deployment C");
        let baseline = system.snapshot_positions.get(&item).copied().expect("baseline C");
        assert!(matches!(record.phase, combat::CombatPhase::Live) && record.revision != record.saved_revision);
        (record.membership_generation, record.revision, record.saved_revision, row.deployment_id, row.current.revision, row.saved.revision, row.epoch, baseline)
    }).await.unwrap();
    let rejected = persist_snapshot(&fixture.db, &candidate_b, crate::db::transaction::CommitMode::Default).await.unwrap();
    assert!(rejected.3.iter().all(|row| row.item_id != item) && rejected.0.iter().all(|id| *id != item) && rejected.1.iter().all(|id| *id != item));
    let after_b = stored_root(&fixture.db, item).await;
    assert_eq!((after_b.x, after_b.y, after_b.z, after_b.shield, after_b.armor, after_b.hull, after_b.shield_at, after_b.pending.as_ref()), (baseline.x, baseline.y, baseline.z, baseline.shield, baseline.armor, baseline.hull, baseline.shield_at, Some(&pending)));
    let (token, generation) = fixture.world.with(fixture.system, move |system| system.begin_combat_transition(item).map(|(token, snapshot)| (token, snapshot.generation))).await.unwrap().unwrap();
    let omitted = capture_snapshot(&handle, &fixture.db).await.unwrap();
    assert!(omitted.guarded.contains(&item) && omitted.deployables.iter().all(|root| root.item_id != item));
    let still = persist_snapshot(&fixture.db, &omitted, crate::db::transaction::CommitMode::Default).await.unwrap();
    assert!(still.3.iter().all(|row| row.item_id != item) && still.0.iter().all(|id| *id != item) && still.1.iter().all(|id| *id != item));
    let after_omit = stored_root(&fixture.db, item).await;
    assert_eq!((after_omit.x, after_omit.y, after_omit.z, after_omit.shield, after_omit.armor, after_omit.hull, after_omit.shield_at, after_omit.pending), (baseline.x, baseline.y, baseline.z, baseline.shield, baseline.armor, baseline.hull, baseline.shield_at, Some(pending.clone())));
    fixture.world.with(fixture.system, move |system| { assert!(system.cancel_combat_transition(item, token, generation)); assert!(matches!(system.actor_combat.get(&item).map(|record| record.phase), Some(combat::CombatPhase::Live))); }).await.unwrap();
    acknowledge_snapshot(&handle, first, written_a).await.unwrap();
    let after_ack = fixture.world.with(fixture.system, move |system| {
        let record = system.actor_combat.get(&item).expect("live after old ack");
        let row = system.deployable(item).expect("deployment after old ack");
        let baseline = system.snapshot_positions.get(&item).copied().expect("baseline after old ack");
        (record.membership_generation, record.revision, record.saved_revision, row.deployment_id, row.current.revision, row.saved.revision, row.epoch, baseline)
    }).await.unwrap();
    assert_eq!(after_ack, before_c);
    assert_ne!(after_ack.2, after_ack.1);
    let pending_after = stored_root(&fixture.db, item).await;
    assert_eq!(pending_after.pending, Some(pending));
    drop(_gate);
    finish(fixture, item).await;
}
