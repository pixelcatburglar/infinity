//! Real nine-type Drop, autonomous motion, asset pickup and terminal flows.
//! Uses the public ship/inventory adapters and the production root producers.
//! Each ignored scenario requires its own dedicated database and process.
use super::{tractor_support as support, depot, jobs, native_scoop, state};
use crate::services::drones::tests::fixture::Fixture;
use infinity_storage::dao::items::{loading::ItemQuery, space_items};
use infinity_core::consts::{FLAG_CARGO, FILETIME_SECOND, CATEGORY_MATERIAL, TYPE_CORPSE};
use marshal::Value;

fn cargo_type(f: &Fixture) -> i32 {
    f.sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_MATERIAL) && ty.published == Some(true)
        && ty.volume.is_some_and(|volume| volume > 0.0 && volume <= 1.0)).unwrap().type_id
}
async fn insert(f: &Fixture, type_id: i32, location: i64, quantity: i64, singleton: bool) -> i64 {
    f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,$5,$6) RETURNING item_id",
        &[&type_id, &f.owner, &location, &FLAG_CARGO, &quantity, &singleton]).await.unwrap().get("item_id")
}
async fn wait_contents(f: &Fixture, unit: i64, target: i64, expected_type: i32) {
    for _ in 0..60 {
        if support::contents(f, unit).await.iter().any(|item| item.type_id == expected_type) { return; }
        assert!(f.world.after(f.system, 1000).await);
    }
    let diagnostic = f.world.with(f.system, move |s| s.automatic_tractor_diagnostic(unit, Some(target))).await;
    panic!("automatic pickup did not materialize its real asset: expected_type={expected_type} {diagnostic:?}");
}
async fn cleanup(f: Fixture, outcome: std::thread::Result<()>) {
    let cleaned = crate::tests::catch_scenario(async {
        // A scenario may fail while its owner is offline. Restore a real
        // fixture ship before using the existing natural damage terminal.
        let hull = infinity_storage::dao::items::loading::load_items(&f.db, ItemQuery::Id(f.ship)).await.unwrap().pop().unwrap();
        let free = infinity_storage::dao::items::space_ships::FreeShip { item_id: f.ship, type_id: hull.type_id,
            owner_id: f.owner, corporation_id: f.client.session.int("corpid").unwrap(),
            alliance_id: -1, pos: [1.0e6, 0.0, 0.0] };
        let cold = crate::services::crimewatch::law::LawCold::acquire(&f.world).await;
        let mut prepared = crate::services::ship::balls::piloted(&f.db, f.sde.clone(), &free, f.owner, 0.0).await.unwrap();
        crate::services::ship::balls::bind_law(&mut prepared, &f.world, &cold).await.unwrap();
        f.world.with(f.system, move |s| {
            s.remove_ball(free.item_id);
            prepared.install(s, |s, ball| s.add_ship(ball));
        }).await.unwrap();
        drop(cold);
        // Destroy remaining deployments through their real terminal, including
        // any cargo can the preceding terminal creates. Never delete lifecycle
        // rows to make the fixture's item deletion bypass its FK.
        let mut sequence = 100;
        loop {
            let roots = f.db.query("SELECT s.item_id FROM game.space_item_state s JOIN game.items i USING(item_id) JOIN game.characters c ON c.character_id=i.owner_id WHERE c.user_id=$1 ORDER BY s.item_id",
                &[&f.account]).await.unwrap();
            if roots.is_empty() { break; }
            for row in roots {
                let root: i64 = row.get("item_id");
                for _ in 0..30 {
                    let busy = f.world.with(f.system, move |s| s.deployable(root).is_some_and(|row|
                        row.tractor.as_ref().is_some_and(|tractor| tractor.in_flight))).await.unwrap();
                    if !busy { break; }
                    assert!(f.world.after(f.system, 1000).await);
                }
                assert!(depot::hit(&f.db, &f.world, f.system, f.ship, root, 1e30, sequence).await.is_some_and(|hit| hit.lethal));
                sequence += 1;
                assert!(space_items::get(&f.db, root).await.unwrap().is_none(), "cleanup awaits the actual terminal");
            }
        }
        let receipts = f.db.query("SELECT deployment_id FROM game.deployable_terminal_receipts WHERE source_owner_id IN (SELECT character_id FROM game.characters WHERE user_id=$1)", &[&f.account]).await.unwrap();
        for row in receipts {
            let id: i64 = row.get("deployment_id");
            for prefix in [format!("deployable-terminal/{id}/"), format!("deployable-lifecycle/{id}/"), format!("deployable-lifecycle/expiry/{id}/")] {
                f.db.execute("DELETE FROM game.jobs WHERE starts_with(job_id,$1)", &[&prefix]).await.unwrap();
            }
        }
        f.db.execute("DELETE FROM game.deployable_terminal_receipts WHERE source_owner_id IN (SELECT character_id FROM game.characters WHERE user_id=$1)", &[&f.account]).await.unwrap();
        f.cleanup().await;
    }).await;
    match (outcome, cleaned) {
        (Err(original), cleanup) => {
            if cleanup.is_err() { eprintln!("additional deployable fixture teardown failed; preserving the original scenario panic"); }
            std::panic::resume_unwind(original);
        }
        (Ok(()), Err(cleanup)) => std::panic::resume_unwind(cleanup),
        (Ok(()), Ok(())) => {}
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run exact in its own process"]
async fn nine_types_tow_and_collect_offline_then_owner_takes_and_scoops() {
    super::start_content_host().await;
    let mut f = support::open().await;
    let outcome = crate::tests::catch_scenario(async {
        let types = [33475,33700,33702,56701,75815,75816,75817,76259,81951];
        let cargo = cargo_type(&f);
        let (foreign, foreign_ship) = f.add_pilot().await;
        crate::services::crimewatch::control::set_safety(&f.db, &f.world, f.owner, crate::services::crimewatch::control::SafetyLevel::Partial).await.unwrap();
        for ty in types {
            let definition = f.sde.space_components.tractor(ty).unwrap().clone();
            let unit = support::drop(&mut f, ty).await;
            let before = state(&f.db, unit).await;
            assert_eq!(before.kind, crate::services::ship::deployables::KIND_TRACTOR);
            assert_eq!(before.expires_at - before.deployed_at, definition.deploy.decay_seconds * FILETIME_SECOND);
            assert_eq!(before.phase_ready_at - before.deployed_at, definition.deploy.activate_seconds * FILETIME_SECOND);
            if ty == 56701 { assert_eq!(definition.deploy.decay_seconds, 172800); }
            support::active(&f, unit).await;
            let position = f.world.ball(f.system, unit).await.unwrap().pos;
            let far = [position[0], position[1] + 8000.0, position[2]];
            let forbidden_pos = [position[0], position[1] + 2000.0, position[2]];
            let forbidden = support::npc(&f, foreign, forbidden_pos, vec![(cargo, 3)]).await;
            let target = if ty == 56701 { support::corpse(&f, foreign, far).await }
                else { support::npc(&f, f.owner, far, vec![(cargo, 2)]).await };
            let pilot = f.world.ball(f.system, f.ship).await.unwrap();
            f.world.unregister_pilot_generation(f.owner, None);
            f.world.remove_ball(f.system, f.ship).await;
            let expected_type = if ty == 56701 { TYPE_CORPSE } else { cargo };
            let expected_owner = if ty == 56701 { foreign } else { f.owner };
            let expected_quantity = if ty == 56701 { 1 } else { 2 };
            let initial = crate::space::dist(position, far);
            let mut moved = false;
            for _ in 0..60 {
                let target_ball = f.world.ball(f.system, target).await;
                if let Some(ball) = &target_ball {
                    if crate::space::dist(position, ball.pos) < initial - 100.0 { moved = true; }
                }
                let held = support::contents(&f, unit).await;
                let collected = held.iter().filter(|item| item.type_id == expected_type && item.owner_id == expected_owner)
                    .map(|item| item.quantity).sum::<i64>() == expected_quantity;
                let target_finished = if ty == 56701 {
                    target_ball.is_none() && held.iter().any(|item| item.item_id == target && item.quantity == 1)
                } else {
                    target_ball.is_some_and(|ball| ball.slim.iter().any(|(key, value)|
                        *key == "isEmpty" && *value == Value::Bool(true)))
                };
                if collected && target_finished { break; }
                assert!(f.world.after(f.system, 1000).await);
            }
            let loot = support::contents(&f, unit).await;
            let diagnostic = if moved { None } else {
                f.world.with(f.system, move |s| (
                    s.automatic_tractor_diagnostic(unit, Some(target)),
                    s.automatic_tractor_diagnostic(unit, Some(forbidden)),
                )).await
            };
            assert!(moved, "the actual target must move, not just a registry field: type={ty} {diagnostic:?} held={:?}",
                loot.iter().map(|item| (item.item_id, item.type_id, item.owner_id, item.quantity)).collect::<Vec<_>>());
            assert_eq!(loot.iter().filter(|item| item.type_id == expected_type).map(|item| item.quantity).sum::<i64>(), if ty == 56701 { 1 } else { 2 });
            assert!(loot.iter().all(|item| item.owner_id == if ty == 56701 { foreign } else { f.owner }));
            let forbidden_ball = f.world.ball(f.system, forbidden).await.unwrap();
            assert!(crate::space::dist(forbidden_ball.pos, forbidden_pos) < 1.0, "Partial safety cannot authorize automatic theft");
            if ty == 56701 {
                assert!(infinity_storage::dao::items::persistent_debris::get(&f.db, target).await.unwrap().is_none());
                assert!(f.world.ball(f.system, target).await.is_none());
            } else {
                assert!(f.world.ball(f.system, target).await.is_some(), "collecting loot must never salvage even the consortium unit");
            }
            let (client, peer) = depot::cold_client(&f.db, &f.sde, &f.world, f.account, f.owner, f.ship, f.system, pilot).await;
            f.client = client;
            assert!(support::inventory_call(&mut f, unit, "List", &[]).await.is_ok());
            assert!(support::inventory_call(&mut f, unit, "GetCapacity", &[]).await.is_ok());
            let (mut outsider, outsider_peer) = crate::services::tests::client(f.db.clone(), foreign).await;
            outsider.world = f.world.clone();
            outsider.session.apply(vec![("charid", Value::Int(foreign)), ("corpid", Value::Int(1)), ("shipid", Value::Int(foreign_ship)),
                ("stationid", Value::None), ("solarsystemid", Value::Int(f.system)), ("solarsystemid2", Value::Int(f.system))]);
            let bound = Value::tuple([Value::Int(unit)]);
            assert!(crate::services::dispatch(&mut outsider, &infinity_service::call::Call { request: None,
                service: crate::services::inventory::INVENTORY, method: "List", args: &[], kwargs: &Value::None,
                bound: true, bind_params: Some(&bound),
            }).await.is_err(), "foreign readers cannot open the automatic hold");
            drop(outsider_peer);
            let extra = insert(&f, cargo, f.ship, 1, false).await;
            let ship = f.ship;
            assert!(support::inventory_call(&mut f, unit, "Add", &[Value::Int(extra), Value::Int(ship)]).await.is_err(), "manual deposits cannot use internal automatic authority");
            let (owner, ship) = (f.owner, f.ship);
            assert_eq!(f.world.with(f.system, move |s| {
                let pilot = s.sampled_ball(ship)?;
                let observed = crate::services::inventory::deployable_access::sample(s, unit, pilot.pos, f64::from(pilot.radius))?;
                Some(crate::services::inventory::deployable_access::admit(&observed, owner,
                    crate::services::inventory::deployable_access::DepotCapability::Refit, infinity_core::time::filetime_now()))
            }).await.flatten(), Some(false));
            if ty != 56701 {
                let item = loot.iter().find(|item| item.type_id == cargo).unwrap().item_id;
                support::take(&mut f, unit, item, 1).await;
                assert_eq!(support::contents(&f, unit).await.iter().map(|item| item.quantity).sum::<i64>(), 1);
            }
            f.world.flush_positions().await.unwrap();
            assert_eq!(state(&f.db, unit).await.expires_at, before.expires_at, "automatic and manual access keep the launch deadline");
            let remaining = support::contents(&f, unit).await;
            native_scoop(&mut f.client, f.system, unit).await.unwrap_or_else(|error| panic!("type={ty}: scoop failed: {error:?}"));
            let receipt = space_items::receipt(&f.db, before.deployment_id).await.unwrap().unwrap();
            assert_eq!(receipt.terminal_kind, "Scoop");
            assert!(f.world.ball(f.system, unit).await.is_none());
            for item in remaining {
                let row = infinity_storage::dao::items::loading::load_items(&f.db, ItemQuery::Id(item.item_id)).await.unwrap().pop().unwrap();
                let can = space_items::get(&f.db, row.location_id).await.unwrap().unwrap();
                assert_eq!(can.kind, crate::services::ship::deployables::KIND_DEPOT_CONTAINER);
                assert_eq!(can.decay_seconds, 7200);
                assert_eq!(row.owner_id, item.owner_id);
                let ship = f.ship;
                support::inventory_call(&mut f, can.item_id, "Add", &[Value::Int(unit), Value::Int(ship)])
                    .await.unwrap_or_else(|error| panic!("type={ty}: unload recovered tractor failed: {error:?}"));
                let recovered = infinity_storage::dao::items::loading::load_items(&f.db, ItemQuery::Id(unit)).await.unwrap().pop().unwrap();
                assert_eq!(recovered.location_id, can.item_id, "the recovered tractor remains a real asset");
                f.world.with(f.system, move |s| s.command(can.item_id, |ball, _, _| {
                    ball.pos[0] += 1.0e8;
                    Vec::new()
                })).await.unwrap();
            }
            drop(peer);
            f.world.remove_ball(f.system, target).await;
            f.world.remove_ball(f.system, forbidden).await;
        }
    }).await;
    cleanup(f, outcome).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run exact in its own process"]
async fn persistent_wreck_hierarchy_capacity_and_combat_terminal_conserve_assets() {
    super::start_content_host().await;
    let mut f = support::open().await;
    let outcome = crate::tests::catch_scenario(async {
        let cargo = cargo_type(&f);
        // Destroy during the first checkpoint window: activation is real, but
        // its durable lifecycle still holds the original deploying revision.
        let early = support::drop(&mut f, 33475).await;
        let early_birth = state(&f.db, early).await;
        support::active(&f, early).await;
        assert_eq!(f.world.with(f.system, move |s| s.deployable(early)
            .map(|row| (row.saved.phase, row.current.phase))).await.flatten(), Some(("deploying", "active")));
        assert_eq!(state(&f.db, early).await.phase, "deploying");
        assert!(depot::hit(&f.db, &f.world, f.system, f.ship, early, 1e30, 1).await.is_some_and(|hit| hit.lethal));
        assert!(space_items::get(&f.db, early).await.unwrap().is_none());
        assert!(f.world.ball(f.system, early).await.is_none());
        let early_receipt = space_items::receipt(&f.db, early_birth.deployment_id).await.unwrap().unwrap();
        assert_eq!(early_receipt.terminal_kind, "Destroyed");
        let unit = support::drop(&mut f, 33475).await;
        let birth = state(&f.db, unit).await;
        support::active(&f, unit).await;
        let position = f.world.ball(f.system, unit).await.unwrap().pos;
        let ty = f.sde.types.iter().find(|ty| ty.group_id == Some(infinity_core::consts::GROUP_WRECK)).unwrap().type_id;
        let root = infinity_storage::dao::items::creation::positioned(&f.db, ty, f.owner, f.system, [position[0],position[1]+8000.0,position[2]]).await.unwrap();
        infinity_storage::dao::items::loot_rights::insert(&f.db, root, &infinity_storage::dao::items::loot_rights::LootRights { owner: f.owner, corporation: None, fleet: None, abandoned: false }).await.unwrap();
        let created_at = infinity_core::time::filetime_now();
        infinity_storage::dao::items::persistent_debris::insert(&f.db, &infinity_storage::dao::items::persistent_debris::DebrisMeta {
            root, source_ship_id: root, killmail_id: None, kind: infinity_storage::dao::items::persistent_debris::DebrisKind::Wreck,
            created_at, expires_at: created_at + infinity_core::time::filetime_ticks_from_seconds(7200),
        }).await.unwrap();
        let cargo_volume = infinity_service::item_volume::item_volume(&f.sde, cargo, false, 1, None).unwrap();
        let capacity = f.sde.space_components.tractor(33475).unwrap().deploy.cargo_capacity_m3;
        let nested_type = f.sde.types.iter().find(|ty| {
            ty.published == Some(true)
                && infinity_service::items::custody::is_ordinary_container(&f.sde, ty.type_id)
                && infinity_service::item_volume::item_volume(&f.sde, ty.type_id, true, 1, None)
                    .is_ok_and(|volume| volume > 0.0 && volume + 2.0 * cargo_volume <= capacity)
                && crate::services::inventory::hold_storage::static_capacity(&f.sde, ty.type_id)
                    .is_ok_and(|capacity| capacity >= 3.0 * cargo_volume)
        }).expect("published nested container fitting the real tractor hold").type_id;
        let nested = insert(&f, nested_type, root, 1, true).await;
        let child = insert(&f, cargo, nested, 3, false).await;
        let loose = insert(&f, cargo, root, 2, false).await;
        let online = f.world.online_session(f.owner);
        let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        f.client.notify_tx = tx.clone();
        f.world.register_pilot(f.owner, tx);
        f.world.set_online_session(f.owner, online);
        f.world.publish_persistent_debris(root).await.unwrap();
        wait_contents(&f, unit, root, nested_type).await;
        let child_row = infinity_storage::dao::items::loading::load_items(&f.db, ItemQuery::Id(child)).await.unwrap().pop().unwrap();
        assert_eq!((child_row.location_id, child_row.owner_id, child_row.quantity), (nested, f.owner, 3));
        assert!(support::contents(&f, unit).await.iter().any(|item| item.item_id == nested));
        assert!(support::contents(&f, unit).await.iter().any(|item| item.item_id == loose));
        let mut delivered = Vec::new();
        for id in [nested, loose] {
            let moved = infinity_service::items::load_items(&f.db, &f.sde, ItemQuery::Id(id)).await.unwrap().pop().unwrap();
            let expected = vec![infinity_service::items::item_row(&moved),
                infinity_service::items::item_change_dict([(infinity_core::consts::IX_LOCATION_ID, Value::Int(root)),
                    (infinity_core::consts::IX_FLAG, Value::Int(i64::from(FLAG_CARGO)))]), Value::None];
            if !delivered.iter().any(|(event, args)| event == "OnItemChange" && *args == expected) {
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while let Some((event, args)) = notices.recv().await {
                        let matches = event == "OnItemChange" && args == expected;
                        delivered.push((event, args));
                        if matches { return; }
                    }
                    panic!("tractor owner notification channel closed");
                }).await.expect("automatic persistent pickup must deliver the original cargo payload to the tractor owner");
            }
        }
        // Refill the same ordinary can after its first successful automatic
        // take, with the real inventory entry that publishes isEmpty=false.
        let system = f.sde.map.system(f.system).unwrap();
        f.db.execute("UPDATE game.characters SET constellation_id=$2, region_id=$3 WHERE character_id=$1",
            &[&f.owner, &system.constellation_id.unwrap(), &system.region_id.unwrap()]).await.unwrap();
        f.client.session.apply(vec![("userid", Value::Int(f.account))]);
        let online = infinity_core::session::OnlineSession::from_session(&f.client.session).unwrap();
        f.world.set_online_session(f.owner, Some(online));
        let first = insert(&f, cargo, f.ship, 1, false).await;
        let params = Value::tuple([Value::Int(f.system), Value::Int(i64::from(infinity_core::consts::GROUP_SOLAR_SYSTEM))]);
        crate::services::ship::dispatch(&mut f.client, &infinity_service::call::Call { request: None,
            service: "ship", method: "Jettison", args: &[Value::list([Value::Int(first)])], kwargs: &Value::None,
            bound: true, bind_params: Some(&params),
        }).await.unwrap().unwrap();
        let can = infinity_storage::dao::items::loading::load_items(&f.db, ItemQuery::Id(first)).await.unwrap().pop().unwrap().location_id;
        let generation = f.world.with(f.system, move |s| s.persistent_generation(can)).await.flatten().unwrap();
        for _ in 0..60 {
            if support::contents(&f, can).await.is_empty() { break; }
            assert!(f.world.after(f.system, 1000).await);
        }
        assert!(support::contents(&f, can).await.is_empty());
        let refill = insert(&f, cargo, f.ship, 3, false).await;
        let ship = f.ship;
        support::inventory_call(&mut f, can, "Add", &[Value::Int(refill), Value::Int(ship)]).await.unwrap();
        for _ in 0..60 {
            if support::contents(&f, can).await.is_empty() { break; }
            assert!(f.world.after(f.system, 1000).await);
        }
        assert!(support::contents(&f, can).await.is_empty(), "refilled same-incarnation cargo is selectable again");
        assert_eq!(f.world.with(f.system, move |s| s.persistent_generation(can)).await.flatten(), Some(generation));
        assert!(support::contents(&f, unit).await.iter().any(|item| item.item_id == refill && item.quantity == 3));
        // A root that owns its own lifecycle cannot be laundered as cargo.
        let other = support::corpse(&f, f.owner, [position[0]+1000.0,position[1],position[2]]).await;
        assert!(f.world.after(f.system, 6000).await);
        assert!(f.world.ball(f.system, other).await.is_some(), "ordinary tractor cannot collect biomass");
        let definition = f.sde.space_components.tractor(33475).unwrap();
        let volume = f.sde.types.get(cargo).unwrap().volume.unwrap();
        let oversized = ((definition.cargo_capacity_m3 / volume).ceil() as i64) + 100;
        let full = support::npc(&f, f.owner, [position[0],position[1]+1000.0,position[2]], vec![(cargo, oversized)]).await;
        assert!(f.world.after(f.system, 12000).await);
        let total: i64 = support::contents(&f, unit).await.iter().filter(|item| item.type_id == cargo).map(|item| item.quantity).sum();
        assert!(total < oversized + 2, "capacity must retain the untaken slice");
        let illegal = infinity_service::identity::Identity::from_session(&f.client.session);
        assert!(crate::services::inventory::movement::move_item(&illegal, &f.db, &f.world, &f.sde, Some(f.system), f.client.notify_tx.clone(),
            &crate::services::inventory::access::Container::Item(unit), other, Some(f.system), Some(FLAG_CARGO), None).await.is_err());
        assert!(depot::hit(&f.db, &f.world, f.system, f.ship, unit, 1e30, 2).await.is_some_and(|hit| hit.lethal));
        let receipt = space_items::receipt(&f.db, birth.deployment_id).await.unwrap().unwrap();
        assert_eq!(receipt.terminal_kind, "Destroyed");
        let evidence = receipt.cargo_evidence.unwrap();
        let lines: Vec<crate::services::ship::deployables::cargo::TerminalCargoLine> = serde_json::from_value(evidence["cargo"].clone()).unwrap();
        for line in lines {
            let row = infinity_storage::dao::items::loading::load_items(&f.db, ItemQuery::Id(line.item_id)).await.unwrap();
            if line.to_can { assert_eq!(row[0].quantity, line.quantity); assert_eq!(row[0].owner_id, line.owner_id); }
            else { assert!(row.is_empty()); }
        }
        assert!(f.world.ball(f.system, unit).await.is_none());
        f.world.remove_ball(f.system, full).await;
        f.world.remove_ball(f.system, root).await;
        f.world.remove_ball(f.system, other).await;
    }).await;
    cleanup(f, outcome).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run exact in its own process"]
async fn fixed_expiry_cold_restoration_and_terminal_assets() {
    super::start_content_host().await;
    let (send, receive) = std::sync::mpsc::channel();
    super::runtime::cold_runtime(move || async move {
        let mut f = support::open().await;
        let unit = support::drop(&mut f, 56701).await;
        support::active(&f, unit).await;
        let row = state(&f.db, unit).await;
        let position = f.world.ball(f.system, unit).await.unwrap().pos;
        // Initial cargo is a full real hold fixture, not a forged capacity or
        // damaged root. A later owner Take must wake the blocked corpse.
        let material = cargo_type(&f);
        let capacity = f.sde.space_components.tractor(56701).unwrap().cargo_capacity_m3;
        let volume = f.sde.types.get(material).unwrap().volume.unwrap();
        let quantity = (capacity / volume).floor() as i64;
        let filling = insert(&f, material, unit, quantity, false).await;
        let room = crate::services::inventory::hold_storage::deployable_room(&f.db, &f.sde, unit, 56701).await.unwrap();
        assert_eq!(room.units(&f.sde, FLAG_CARGO, TYPE_CORPSE, true, 1).unwrap(), 0);
        let corpse = support::corpse(&f, f.owner, [position[0],position[1]+8000.0,position[2]]).await;
        assert!(f.world.after(f.system, 20000).await);
        let corpse_row = infinity_storage::dao::items::loading::load_items(&f.db, ItemQuery::Id(corpse)).await.unwrap().pop().unwrap();
        assert_eq!((corpse_row.location_id, corpse_row.quantity), (f.system, 1), "full hold retains the real corpse");
        let parked = f.world.ball(f.system, corpse).await.unwrap().pos;
        assert!(f.world.after(f.system, 11000).await);
        assert_eq!(f.world.ball(f.system, corpse).await.unwrap().pos, parked, "capacity block stops recurring pull attempts");
        let corpse_volume = f.sde.types.get(TYPE_CORPSE).unwrap().volume.unwrap();
        let release = ((corpse_volume / volume).ceil() as i64) + 1;
        support::take(&mut f, unit, filling, release).await;
        wait_contents(&f, unit, corpse, TYPE_CORPSE).await;
        f.world.flush_positions().await.unwrap();
        let pilot = f.world.ball(f.system, f.ship).await.unwrap();
        send.send((f.account,f.owner,f.ship,f.system,unit,row.deployment_id,row.expires_at,corpse,pilot)).unwrap();
    }).await.unwrap();
    let (account,owner,ship,system,unit,deployment,expires,corpse,pilot) = receive.recv().unwrap();
    let next = super::runtime::cold_runtime(move || async move {
        let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let world = crate::space::World::new(db.clone(), sde.clone(), 1);
        world.system(system).await.unwrap();
        assert!(world.ball(system, unit).await.is_some());
        assert!(world.ball(system, corpse).await.is_none());
        assert_eq!(state(&db, unit).await.expires_at, expires);
        assert!(world.with(system, move |s| s.deployable(unit).is_some_and(|row| row.tractor.is_some() && row.current.expires_at == expires)).await.unwrap());
        let (_client, _peer) = depot::cold_client(&db,&sde,&world,account,owner,ship,system,pilot).await;
        // Advance only the real deadline fixture; never corrupt an inventory row.
        world.flush_positions().await.unwrap();
        db.execute("UPDATE game.space_item_state SET expires_at=$2 WHERE item_id=$1", &[&unit, &(infinity_core::time::filetime_now()-1)]).await.unwrap();
    }).await;
    let outcome = match next {
        Ok(()) => super::runtime::cold_runtime(move || async move {
            let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
            let sde = crate::tests::shared_sde(&db).await;
            let world = crate::space::World::new(db.clone(), sde, 1);
            jobs::handle_lifecycle(db.clone(),world.clone(),depot::lifecycle_job(&db,&jobs::expiry_id(deployment,expires)).await).await.unwrap();
            world.system(system).await.unwrap();
            assert!(world.ball(system,unit).await.is_none());
            assert!(infinity_storage::dao::items::loading::load_items(&db,ItemQuery::Ids(&[unit,corpse])).await.unwrap().is_empty());
            let receipt = space_items::receipt(&db,deployment).await.unwrap().unwrap();
            assert_eq!(receipt.terminal_kind,"Expired");
            assert!(receipt.cargo_evidence.unwrap()["can"].is_null());
        }).await,
        Err(error) => Err(error),
    };
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    super::runtime::cleanup_cold(&db,crate::services::tests::fixture::Fixture { account,character: owner },Some((unit,Some((deployment,0)))),super::runtime::runtime_outcome(outcome)).await;
}
