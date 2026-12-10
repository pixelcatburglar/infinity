//! Real persistent loot-root coverage through the public inventory path:
//! one committed unauthorized take publishes the frozen suspect deadline
//! through the pending consequence, a cancelled waiter still settles its
//! committed attempt exactly once, and a real in-transaction rollback
//! settles the slot RolledBack with the original error and no stranding.

use super::*;

/// Positioned cargo-container roots with a frozen rights tuple and their
/// real debris balls: the same persistent loot roots `positioned_roots`
/// restores cold. A root that only exists as a database row is one the
/// scene can never adjudicate.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn persistent_take_commit_publishes_suspect_and_rollback_settles() {
    let mut f = space_empire().await;
    let taker = f.fixture.character;
    let mate = fixture::create(&f.db).await.unwrap();
    let container_type = f.sde.types.iter().find(|t| t.group_id == Some(infinity_core::consts::GROUP_CARGO_CONTAINER)
        && t.type_id != crate::services::crimewatch::loot::TYPE_PLANETARY_LAUNCH_CONTAINER).unwrap().type_id;
    let radius = f.sde.types.get(container_type).and_then(|t| t.radius).unwrap_or(100.0) as f32;
    let now = infinity_core::time::filetime_now();
    let root = infinity_storage::dao::items::creation::positioned(&f.db, container_type, mate.character, f.system, [50.0; 3]).await.unwrap();
    let root2 = infinity_storage::dao::items::creation::positioned(&f.db, container_type, mate.character, f.system, [60.0; 3]).await.unwrap();
    let root3 = infinity_storage::dao::items::creation::positioned(&f.db, container_type, mate.character, f.system, [70.0; 3]).await.unwrap();
    let rights = infinity_storage::dao::items::loot_rights::LootRights { owner: mate.character, corporation: None, fleet: None, abandoned: false };
    for id in [root, root2, root3] {
        infinity_storage::dao::items::loot_rights::insert(&f.db, id, &rights).await.unwrap();
    }
    for (id, pos) in [(root, [50.0; 3]), (root2, [60.0; 3]), (root3, [70.0; 3])] {
        f.world.add_ship(f.system, crate::services::combat::groups_health::wreck::debris_ball(
            id, container_type, mate.character, 1, pos, radius, None, false, infinity_core::time::now_ms())).await.unwrap();
    }
    let item = infinity_storage::dao::items::transfers::insert(&f.db, f.loot_type, mate.character, root, FLAG_CARGO, 1).await.unwrap();
    let item2 = infinity_storage::dao::items::transfers::insert(&f.db, f.loot_type, mate.character, root2, FLAG_CARGO, 1).await.unwrap();
    let item3 = infinity_storage::dao::items::transfers::insert(&f.db, f.loot_type, mate.character, root3, FLAG_CARGO, 1).await.unwrap();
    let control = control_client().await;
    let gate = 0x5abc0021_i32 ^ (taker as i32);
    let tag = format!("loot_take_gate_{taker}");
    let business_name = format!("{}_b", f.pool_name);
    let commit_db = named_db(&business_name).await;
    commit_db.query_one("SELECT 1", &[]).await.unwrap();
    control.observe_pools(&[f.pool_name.clone(), business_name.clone()]).await;
    let scenario = crate::tests::catch_scenario(async {
        admit_pilot(&f, taker, f.ship, 1).await;
        crate::services::crimewatch::control::set_safety(&f.db, &f.world, taker,
            crate::services::crimewatch::control::SafetyLevel::Partial).await.unwrap();
        let params = bound_params(&mut f.client, "GetInventoryFromId", &[Value::Int(f.ship)]).await;
        let none = Value::Dict(vec![]);
        let (flag_tx, mut flag_notices) = tokio::sync::mpsc::unbounded_channel();
        f.world.register_pilot(taker, flag_tx);
        // COMMIT: the real take publishes the frozen suspect deadline and
        // frees the pending slot.
        call(&mut f.client, "Add", &params, &[Value::Int(item), Value::Int(root)], &none).await.unwrap();
        let snap = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
        let first_deadline = snap.suspect.expect("a committed unauthorized take publishes the frozen deadline");
        assert!(first_deadline > now, "the frozen deadline is in the future, got {first_deadline}");
        assert!(snap.loot_pending.is_none(), "the committed consequence slot clears");
        // CANCEL: the deferred COMMIT gate makes the outcome ambiguous while
        // the caller's waiter is dropped; the owned task still finishes its
        // commit, its single journal and its one suspect flag.
        while flag_notices.try_recv().is_ok() {}
        let before_gate = infinity_core::time::filetime_now();
        control.gate_fn(&tag, gate).await;
        control.client.execute(&format!("CREATE CONSTRAINT TRIGGER {tag} AFTER INSERT ON game.progress_events DEFERRABLE INITIALLY DEFERRED
            FOR EACH ROW WHEN (NEW.source_key LIKE 'LootTaken:{taker}/{item2}/%') EXECUTE FUNCTION game.{tag}()"), &[]).await.unwrap();
        control.hold(gate).await;
        // The business call runs on isolated pool B so pool P stays free to
        // observe the gated COMMIT and the later settlement.
        let proof_db = std::mem::replace(&mut f.client.db, commit_db.clone());
        let args = [Value::Int(item2), Value::Int(root2)];
        let mut add: Pin<Box<dyn Future<Output = Result<Value, CallError>> + '_>> =
            Box::pin(call(&mut f.client, "Add", &params, &args, &none));
        let (ready, _business_pid) = drive_gated(&f.db, &control, &mut add, "%commit%").await;
        assert!(ready.is_none(), "business request completed before COMMIT gate: {ready:?}");
        drop(add);
        control.release().await;
        // The owned task completes on pool B with no waiter: the slot clears
        // only inside its committed dispatch, so waiting for it is the exact
        // completion signal.
        f.client.db = proof_db;
        control.wait_pools(&[business_name.clone()]).await;
        control.wait_backends().await;
        tokio::time::timeout(WAIT, async {
            loop {
                if crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap().loot_pending.is_none() { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("the cancelled waiter's owned task never cleared its slot");
        let row = f.db.query_one("SELECT location_id, flag_id, quantity FROM game.items WHERE item_id=$1", &[&item2]).await.unwrap();
        assert_eq!((row.get::<_, i64>("location_id"), row.get::<_, i32>("flag_id"), row.get::<_, i64>("quantity")),
            (f.ship, FLAG_CARGO, 1), "a cancelled waiter still committed its take exactly once");
        assert_eq!(f.db.query_one("SELECT count(*) AS c FROM game.progress_events WHERE source_key LIKE $1",
            &[&format!("LootTaken:{taker}/{item2}/%")]).await.unwrap().get::<_, i64>("c"), 1,
            "the cancelled take journaled exactly one receipt");
        let snap = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
        let suspect = snap.suspect.expect("the owned task published its own frozen deadline");
        let (lo, hi) = (crate::services::crimewatch::loot::suspect_deadline(before_gate),
            crate::services::crimewatch::loot::suspect_deadline(infinity_core::time::filetime_now()));
        assert!(suspect > first_deadline && (lo..=hi).contains(&suspect),
            "the cancelled attempt publishes only its own frozen deadline, got {suspect} after {first_deadline} want in [{lo},{hi}]");
        assert_eq!(std::iter::from_fn(|| flag_notices.try_recv().ok())
            .filter(|(name, args)| name == "OnCriminalTimerUpdate" && args.get(1).and_then(Value::as_int) == Some(suspect))
            .count(), 1, "the owned task announced its committed suspect deadline exactly once");
        // ROLLBACK: a real open trade reservation fails the locked removal
        // inside the transaction; the owned proof settles the slot
        // RolledBack, the original error reaches the caller and the item
        // stays at its source.
        let station = f.sde.map.stations().next().unwrap().station_id;
        f.db.execute("INSERT INTO game.trades (trade_id, station_id, char_a, char_b, state, created_at, updated_at) VALUES ($1,$2,$3,$4,'open',$5,$5)",
            &[&root3, &station, &taker, &mate.character, &now]).await.unwrap();
        let refused = call(&mut f.client, "Add", &params, &[Value::Int(item3), Value::Int(root3)], &none).await;
        assert!(refused.is_err(), "a reserved removal refuses, got {refused:?}");
        let snap = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
        assert!(snap.loot_pending.is_none(), "a proven rollback clears the slot");
        let row = f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&item3]).await.unwrap();
        assert_eq!(row.get::<_, i64>("location_id"), root3, "a proven rollback keeps the source row");
    }).await;
    let mut cleanup = Vec::new();
    let release = crate::tests::catch_scenario(async {
        control.client.execute("COMMIT", &[]).await.expect("release test gate during cleanup");
    }).await;
    let mut safe = release.is_ok();
    cleanup.push(release);
    if safe {
        let pools = crate::tests::catch_scenario(async { control.wait_pools(&[f.pool_name.clone(), business_name]).await; }).await;
        let backends = crate::tests::catch_scenario(async { control.wait_backends().await; }).await;
        safe = pools.is_ok() && backends.is_ok();
        cleanup.extend([pools, backends]);
    }
    if safe {
        cleanup.push(crate::tests::catch_scenario(async {
            control.gate_uninstall(&tag, &["game.progress_events"]).await;
        }).await);
        cleanup.push(crate::tests::catch_scenario(async {
            f.db.execute("DELETE FROM game.progress_deliveries WHERE event_id IN (SELECT event_id FROM game.progress_events WHERE source_key LIKE $1)", &[&format!("LootTaken:{taker}/%")]).await.unwrap();
            f.db.execute("DELETE FROM game.progress_events WHERE source_key LIKE $1", &[&format!("LootTaken:{taker}/%")]).await.unwrap();
            f.db.execute("DELETE FROM game.trades WHERE trade_id=$1", &[&root3]).await.unwrap();
            f.world.remove_ball(f.system, f.ship).await;
            for id in [root, root2, root3] { f.world.remove_ball(f.system, id).await; }
            f.db.execute("DELETE FROM game.items WHERE item_id = ANY($1)", &[&&[root, root2, root3, item, item2, item3][..]]).await.unwrap();
        }).await);
    }
    drop(commit_db);
    let mut driver = control.into_driver();
    cleanup.push(crate::tests::catch_scenario(async { wait_driver(&mut driver).await; }).await);
    if safe {
        cleanup.push(crate::tests::catch_scenario(async { fixture::cleanup(&f.db, mate).await.unwrap(); }).await);
        cleanup.push(crate::tests::catch_scenario(async { fixture::cleanup(&f.db, f.fixture).await.unwrap(); }).await);
    }
    drop(f.db);
    report_cleanup_failures(&cleanup);
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
    for outcome in cleanup { if let Err(panic) = outcome { std::panic::resume_unwind(panic); } }
}

    /// A foreign loot take evaluates its rights live through the real client
    /// path: Full safety reports the real CustomNotify refusal, Partial
    /// admits the nonzero take and its committed delta publishes the frozen
    /// suspect deadline once, a rights-less `beyonce.CmdAbandonLoot` refuses,
    /// and the corp-sharing holder's same real call abandons the root for
    /// everyone.
    #[tokio::test]
    #[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
    async fn unauthorized_take_enforces_safety_and_publishes_suspect() {
        let mut f = space_empire().await;
        let taker = f.fixture.character;
        let station = f.sde.map.stations().next().unwrap().station_id;
        let mate = fixture::create(&f.db).await.unwrap();
        let corp = fixture::create_corporation(&f.db, mate.character, station).await.unwrap();
        fixture::assign_corporation(&f.db, mate.character, corp, 0).await.unwrap();
        // The mate's real hull: the same positioned creation, selection and
        // undock rows `create_ship`'s space path writes, never an invented id.
        let mate_ship = infinity_storage::dao::items::creation::positioned(&f.db, f.ship_type, mate.character, f.system, [30.0; 3]).await.unwrap();
        infinity_storage::dao::characters::selection::set_ship(&f.db, mate.character, mate_ship).await.unwrap();
        crate::dao::characters::ship::tests::undock(&f.db, mate.character, f.system).await.unwrap();
        infinity_storage::dao::items::ship_assembly::begin_new(&f.db, &[mate_ship]).await.unwrap();
        let scenario = crate::tests::catch_scenario(async {
            // The taker's hull admits through the real piloted-ship path:
            // its combat record and cold law are what a live undock builds.
            admit_pilot(&f, taker, f.ship, 1).await;
            let radius = f.sde.types.get(f.wreck_type).and_then(|t| t.radius).unwrap_or(100.0) as f32;
            let (wreck_type, system) = (f.wreck_type, f.system);
            let root = f.world.with(system, move |s| s.npc_wreck_spawn(wreck_type, 90_000_001, corp, [0.0; 3], radius, None,
                vec![(f.loot_type, 2), (f.loot_type, 1)])).await.unwrap().expect("reserved ids");
            let loot_ids = view(&f, root).await.unwrap().iter().map(|row| row.0).collect::<Vec<_>>();
            let params = bound_params(&mut f.client, "GetInventoryFromId", &[Value::Int(f.ship)]).await;
            let none = Value::Dict(vec![]);
            crate::services::crimewatch::control::set_safety(&f.db, &f.world, taker,
                crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
            let refused = call(&mut f.client, "Add", &params,
                &[Value::Int(loot_ids[0]), Value::Int(root)], &none).await;
            assert!(matches!(&refused, Err(CallError::User { msg, dict })
                if msg.as_str() == messages::MSG_CUSTOM_NOTIFY && dict.len() == 1 && dict[0].0 == "notify"
                    && dict[0].1.as_text().as_deref() == Some(messages::crimewatch::SAFETY_PREVENTS_ACTION)),
                "Full safety reports the real CustomNotify refusal, got {refused:?}");
            // A refused take moves nothing and owes nothing: the stacks, the
            // suspect flag and the pending slot are all untouched.
            assert_eq!(view(&f, root).await.unwrap().len(), 2, "a refused take moves nothing");
            let snap = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
            assert!(snap.suspect.is_none() && snap.loot_pending.is_none(),
                "a refused take owes no consequence and claims no slot");
            crate::services::crimewatch::control::set_safety(&f.db, &f.world, taker,
                crate::services::crimewatch::control::SafetyLevel::Partial).await.unwrap();
            call(&mut f.client, "Add", &params, &[Value::Int(loot_ids[0]), Value::Int(root)], &none).await.unwrap();
            let now = infinity_core::time::filetime_now();
            let suspect = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap().suspect;
            assert!(suspect.is_some_and(|until| until > now),
                "a committed unauthorized take publishes the frozen suspect deadline, got {suspect:?}");
            // A rights-less in-scene caller's real `CmdAbandonLoot` refuses;
            // the corp-sharing holder's same call abandons for everyone.
            f.world.register_pilot(taker, f.client.notify_tx.clone());
            f.world.set_online_session(taker, infinity_core::session::OnlineSession::from_session(&f.client.session));
            let abandon = infinity_service::call::Call { request: None, service: "beyonce", method: "CmdAbandonLoot",
                args: &[Value::list([Value::Int(root)])], kwargs: &none, bound: false, bind_params: None };
            assert!(dispatch(&mut f.client, &abandon).await.is_err(),
                "a rights-less caller cannot abandon");
            admit_pilot(&f, mate.character, mate_ship, corp).await;
            let (_mate_listener, _mate_peer, mut mate_client) = crate::services::tests::connected_client(
                f.db.clone(), f.sde.clone(), f.world.clone(),
                std::sync::Arc::new(infinity_config::Config::default()),
                crate::handshake::Login { user_id: 1, user_name: "test".into(), role: 0, client_id: 2, session_id: 2, language_id: "EN".into() }).await;
            mate_client.session.apply(vec![("charid", Value::Int(mate.character)), ("corpid", Value::Int(corp)),
                ("shipid", Value::Int(mate_ship)), ("solarsystemid", Value::Int(f.system)), ("solarsystemid2", Value::Int(f.system))]);
            f.world.register_pilot(mate.character, mate_client.notify_tx.clone());
            f.world.set_online_session(mate.character, infinity_core::session::OnlineSession::from_session(&mate_client.session));
            dispatch(&mut mate_client, &abandon).await
                .unwrap_or_else(|e| panic!("a shared rights holder abandons: {e:?}"));
            // The abandoned flag keeps the same take free for the stranger.
            call(&mut f.client, "Add", &params, &[Value::Int(loot_ids[1]), Value::Int(root)], &none).await.unwrap();
        }).await;
        let mut cleanup = Vec::new();
        cleanup.push(crate::tests::catch_scenario(async {
            f.world.remove_ball(f.system, f.ship).await;
            f.world.remove_ball(f.system, mate_ship).await; }).await);
        cleanup.push(crate::tests::catch_scenario(async { fixture::cleanup_corporation(&f.db, corp, &[mate.character], 0).await.unwrap(); }).await);
        cleanup.push(crate::tests::catch_scenario(async { fixture::cleanup(&f.db, mate).await.unwrap(); }).await);
        cleanup.push(crate::tests::catch_scenario(async { fixture::cleanup(&f.db, f.fixture).await.unwrap(); }).await);
        drop(f.db);
        report_cleanup_failures(&cleanup);
        if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
        for outcome in cleanup { if let Err(panic) = outcome { std::panic::resume_unwind(panic); } }
    }

    /// The caller corporation's friendly-fire legality is part of the real
    /// take verdict: while the corporation row reports it legal a corp-mate's
    /// take is free through the root's stamped corporation, and once it is
    /// off and the caller's resident law re-binds the same take owes the
    /// suspect consequence: Full refuses first, Partial commits it.
    #[tokio::test]
    #[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
    async fn corp_friendly_fire_changes_take_permission() {
        let mut f = space_empire().await;
        let taker = f.fixture.character;
        let station = f.sde.map.stations().next().unwrap().station_id;
        let mate = fixture::create(&f.db).await.unwrap();
        let corp = fixture::create_corporation(&f.db, mate.character, station).await.unwrap();
        fixture::assign_corporation(&f.db, mate.character, corp, 0).await.unwrap();
        fixture::assign_corporation(&f.db, taker, corp, 0).await.unwrap();
        f.db.execute("UPDATE game.corporations SET friendly_fire=true WHERE corporation_id=$1", &[&corp]).await.unwrap();
        let container_type = f.sde.types.iter().find(|t| t.group_id == Some(infinity_core::consts::GROUP_CARGO_CONTAINER)
            && t.type_id != crate::services::crimewatch::loot::TYPE_PLANETARY_LAUNCH_CONTAINER).unwrap().type_id;
        let radius = f.sde.types.get(container_type).and_then(|t| t.radius).unwrap_or(100.0) as f32;
        let root = infinity_storage::dao::items::creation::positioned(&f.db, container_type, mate.character, f.system, [50.0; 3]).await.unwrap();
        // A rights tuple frozen before the corporation membership leaves only
        // the friendly-fire branch: the root's stamped corporation and the
        // caller's resident law decide, never a fabricated flag.
        let rights = infinity_storage::dao::items::loot_rights::LootRights { owner: mate.character, corporation: None, fleet: None, abandoned: false };
        infinity_storage::dao::items::loot_rights::insert(&f.db, root, &rights).await.unwrap();
        f.world.add_ship(f.system, crate::services::combat::groups_health::wreck::debris_ball(
            root, container_type, mate.character, corp, [50.0; 3], radius, None, false, infinity_core::time::now_ms())).await.unwrap();
        let item = infinity_storage::dao::items::transfers::insert(&f.db, f.loot_type, mate.character, root, FLAG_CARGO, 1).await.unwrap();
        let item2 = infinity_storage::dao::items::transfers::insert(&f.db, f.loot_type, mate.character, root, FLAG_CARGO, 1).await.unwrap();
        let scenario = crate::tests::catch_scenario(async {
            admit_pilot(&f, taker, f.ship, corp).await;
            f.client.session.apply(vec![("corpid", Value::Int(corp))]);
            let params = bound_params(&mut f.client, "GetInventoryFromId", &[Value::Int(f.ship)]).await;
            let none = Value::Dict(vec![]);
            // Friendly fire is legal: the same-corp take passes even under
            // Full; the take itself proves the branch granted the rights.
            crate::services::crimewatch::control::set_safety(&f.db, &f.world, taker,
                crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
            call(&mut f.client, "Add", &params, &[Value::Int(item), Value::Int(root)], &none).await.unwrap();
            let snap = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
            assert!(snap.suspect.is_none() && snap.loot_pending.is_none(),
                "a friendly-fire-legal take owes no consequence and claims no slot");
            // The legality flipped off: the re-bound resident law refuses
            // Full and requires Partial, and the committed take owes the
            // suspect consequence.
            f.db.execute("UPDATE game.corporations SET friendly_fire=false WHERE corporation_id=$1", &[&corp]).await.unwrap();
            f.world.remove_ball(f.system, f.ship).await;
            admit_pilot(&f, taker, f.ship, corp).await;
            crate::services::crimewatch::control::set_safety(&f.db, &f.world, taker,
                crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
            let refused = call(&mut f.client, "Add", &params, &[Value::Int(item2), Value::Int(root)], &none).await;
            assert!(matches!(&refused, Err(CallError::User { msg, dict })
                if msg.as_str() == messages::MSG_CUSTOM_NOTIFY && dict.len() == 1 && dict[0].0 == "notify"
                    && dict[0].1.as_text().as_deref() == Some(messages::crimewatch::SAFETY_PREVENTS_ACTION)),
                "Full safety reports the real CustomNotify refusal, got {refused:?}");
            let row = f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&item2]).await.unwrap();
            assert_eq!(row.get::<_, i64>("location_id"), root, "a refused take moves nothing");
            let snap = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
            assert!(snap.suspect.is_none() && snap.loot_pending.is_none(),
                "a refused take owes no consequence and claims no slot");
            crate::services::crimewatch::control::set_safety(&f.db, &f.world, taker,
                crate::services::crimewatch::control::SafetyLevel::Partial).await.unwrap();
            call(&mut f.client, "Add", &params, &[Value::Int(item2), Value::Int(root)], &none).await.unwrap();
            let snap = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
            assert!(snap.suspect.is_some() && snap.loot_pending.is_none(),
                "the same take owes the suspect consequence once legality is off");
        }).await;
        let mut cleanup = Vec::new();
        cleanup.push(crate::tests::catch_scenario(async {
            f.world.remove_ball(f.system, f.ship).await;
            f.world.remove_ball(f.system, root).await;
            f.db.execute("DELETE FROM game.items WHERE item_id = ANY($1)", &[&&[root, item, item2][..]]).await.unwrap(); }).await);
        cleanup.push(crate::tests::catch_scenario(async { fixture::cleanup_corporation(&f.db, corp, &[mate.character, taker], 0).await.unwrap(); }).await);
        cleanup.push(crate::tests::catch_scenario(async { fixture::cleanup(&f.db, mate).await.unwrap(); }).await);
        cleanup.push(crate::tests::catch_scenario(async { fixture::cleanup(&f.db, f.fixture).await.unwrap(); }).await);
        drop(f.db);
        report_cleanup_failures(&cleanup);
        if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
        for outcome in cleanup { if let Err(panic) = outcome { std::panic::resume_unwind(panic); } }
    }

    #[tokio::test]
    #[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
    async fn nested_loss_debris_uses_outer_rights_before_personal_shortcut() {
        let mut f = space_empire().await;
        let taker = f.fixture.character;
        let owner = fixture::create(&f.db).await.unwrap();
        let container_type = f.sde.types.iter().find(|t| t.group_id == Some(infinity_core::consts::GROUP_CARGO_CONTAINER)
            && t.type_id != crate::services::crimewatch::loot::TYPE_PLANETARY_LAUNCH_CONTAINER).unwrap().type_id;
        let radius = f.sde.types.get(container_type).and_then(|t| t.radius).unwrap_or(100.0) as f32;
        let root = infinity_storage::dao::items::creation::positioned(&f.db, container_type, owner.character, f.system, [50.0; 3]).await.unwrap();
        let inner = infinity_storage::dao::items::creation::rookie_ship(&f.db, container_type, taker, root, FLAG_CARGO).await.unwrap();
        let item = infinity_storage::dao::items::transfers::insert(&f.db, f.loot_type, taker, inner, FLAG_CARGO, 2).await.unwrap();
        let nested_ship = infinity_storage::dao::items::creation::rookie_ship(&f.db, f.ship_type, owner.character, root, FLAG_CARGO).await.unwrap();
        let ship_cargo = infinity_storage::dao::items::transfers::insert(&f.db, f.loot_type, owner.character, nested_ship, FLAG_CARGO, 1).await.unwrap();
        let fitted = infinity_storage::dao::items::creation::rookie_ship(&f.db, f.loot_type, owner.character, nested_ship, infinity_core::consts::FLAG_FITTING_FIRST).await.unwrap();
        let now = infinity_core::time::filetime_now();
        let deadline = now + 7200 * infinity_core::consts::FILETIME_SECOND;
        infinity_storage::dao::items::persistent_debris::insert(&f.db, &infinity_storage::dao::items::persistent_debris::DebrisMeta {
            root, source_ship_id: root, killmail_id: None, kind: infinity_storage::dao::items::persistent_debris::DebrisKind::ResidualCan,
            created_at: now, expires_at: deadline,
        }).await.unwrap();
        infinity_storage::dao::items::loot_rights::insert(&f.db, root, &infinity_storage::dao::items::loot_rights::LootRights {
            owner: owner.character, corporation: None, fleet: None, abandoned: false,
        }).await.unwrap();
        f.world.add_ship(f.system, crate::services::combat::groups_health::wreck::debris_ball(
            root, container_type, owner.character, 1, [50.0; 3], radius, None, false, infinity_core::time::now_ms())).await.unwrap();
        let scenario = crate::tests::catch_scenario(async {
            admit_pilot(&f, taker, f.ship, 1).await;
            let endpoint = crate::services::inventory::reachability::Endpoint { location: nested_ship, flag: FLAG_CARGO };
            let identity = infinity_service::identity::Identity::from_session(&f.client.session);
            let reach = crate::services::inventory::reachability::Reachability::capture(&identity, &f.db, &f.world, Some(f.system), &[endpoint, endpoint]).await.unwrap();
            let checked = reach.inspect_mixed(&f.db, &f.sde, &[endpoint, endpoint], &[true, false]).await.unwrap();
            assert_eq!(checked.admitted, [true, false], "source and destination authority must not collapse");
            let fitted_endpoint = crate::services::inventory::reachability::Endpoint { location: nested_ship, flag: infinity_core::consts::FLAG_FITTING_FIRST };
            let fitted_reach = crate::services::inventory::reachability::Reachability::capture(&identity, &f.db, &f.world, Some(f.system), &[fitted_endpoint, fitted_endpoint]).await.unwrap();
            let fitted_checked = fitted_reach.inspect_mixed(&f.db, &f.sde, &[fitted_endpoint, fitted_endpoint], &[true, false]).await.unwrap();
            assert_eq!(fitted_checked.admitted, [true, false]);
            let bind = Value::Tuple(vec![Value::Int(f.system), Value::Int(i64::from(infinity_core::consts::GROUP_SOLAR_SYSTEM))]);
            let kwargs = Value::Dict(vec![]);
            let contents = dispatch(&mut f.client, &Call { request: None, service: "invbroker", method: "GetContainerContents",
                args: &[Value::Int(nested_ship), Value::Int(f.system)], kwargs: &kwargs, bound: true, bind_params: Some(&bind) }).await.unwrap();
            assert!(contents.items().unwrap().iter().any(|row| field(row, "itemID").and_then(|value| value.as_int()) == Some(ship_cargo)));
            assert!(contents.items().unwrap().iter().any(|row| field(row, "itemID").and_then(|value| value.as_int()) == Some(fitted)));
            let params = bound_params(&mut f.client, "GetInventoryFromId", &[Value::Int(f.ship)]).await;
            let none = Value::Dict(vec![]);
            crate::services::crimewatch::control::set_safety(&f.db, &f.world, taker,
                crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
            let refused = call(&mut f.client, "Add", &params, &[Value::Int(item), Value::Int(inner)], &none).await;
            assert!(matches!(&refused, Err(CallError::User { msg, dict })
                if msg.as_str() == messages::MSG_CUSTOM_NOTIFY && dict.first().is_some_and(|entry|
                    entry.1.as_text().as_deref() == Some(messages::crimewatch::SAFETY_PREVENTS_ACTION))));
            let before = f.db.query_one("SELECT owner_id, location_id, quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
            assert_eq!((before.get::<_, i64>("owner_id"), before.get::<_, i64>("location_id"), before.get::<_, i64>("quantity")), (taker, inner, 2));
            let state = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
            assert!(state.suspect.is_none() && state.loot_pending.is_none());
            crate::services::crimewatch::control::set_safety(&f.db, &f.world, taker,
                crate::services::crimewatch::control::SafetyLevel::Partial).await.unwrap();
            call(&mut f.client, "Add", &params, &[Value::Int(item), Value::Int(inner)], &none).await.unwrap();
            let after = f.db.query_one("SELECT owner_id, location_id, quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
            assert_eq!((after.get::<_, i64>("owner_id"), after.get::<_, i64>("location_id"), after.get::<_, i64>("quantity")), (taker, f.ship, 2));
            let state = crate::services::crimewatch::control::snapshot(&f.db, taker).await.unwrap();
            assert!(state.suspect.is_some() && state.loot_pending.is_none());
            call(&mut f.client, "Add", &params, &[Value::Int(ship_cargo), Value::Int(nested_ship)], &none).await.unwrap();
            let cargo_location: i64 = f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&ship_cargo]).await.unwrap().get("location_id");
            assert_eq!(cargo_location, f.ship);
            call(&mut f.client, "Add", &params, &[Value::Int(fitted), Value::Int(nested_ship)], &none).await.unwrap();
            let fitted_location: i64 = f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&fitted]).await.unwrap().get("location_id");
            assert_eq!(fitted_location, f.ship);
        }).await;
        for moved in [item, ship_cargo, fitted] {
            let source_pattern = format!("LootTaken:{taker}/{moved}/%");
            f.db.execute("DELETE FROM game.progress_deliveries WHERE event_id IN (SELECT event_id FROM game.progress_events WHERE source_key LIKE $1)", &[&source_pattern]).await.unwrap();
            f.db.execute("DELETE FROM game.progress_events WHERE source_key LIKE $1", &[&source_pattern]).await.unwrap();
        }
        f.world.remove_ball(f.system, root).await;
        f.world.remove_ball(f.system, f.ship).await;
        f.db.execute("DELETE FROM game.items WHERE item_id=ANY($1)", &[&&[root, inner, item, nested_ship, ship_cargo, fitted][..]]).await.unwrap();
        fixture::cleanup(&f.db, owner).await.unwrap();
        fixture::cleanup(&f.db, f.fixture).await.unwrap();
        if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
    }
