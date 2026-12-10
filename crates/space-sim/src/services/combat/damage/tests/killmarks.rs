//! Durable killmark source, transition, and reconciliation regressions.
use super::*;
use std::future::Future;

fn excluded_groups() -> Vec<i32> {
    let data: serde_json::Value = serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/auto_killmarks/data/policy.json"))).unwrap();
    data["excluded_victim_groups"].as_array().unwrap().iter().map(|id| i32::try_from(id.as_i64().unwrap()).unwrap()).collect()
}

mod reconciliation;


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn natural_fatal_source_survives_completed_dock() { departure_source_scenario(Departure::Dock).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn natural_fatal_source_survives_dock_then_station_board() { departure_source_scenario(Departure::DockBoard).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn natural_fatal_source_survives_in_space_boarding_away() { departure_source_scenario(Departure::SpaceBoard).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn natural_fatal_source_survives_stargate_jump() { departure_source_scenario(Departure::Jump).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn natural_fatal_source_survives_cross_system_transfer() { departure_source_scenario(Departure::Transfer).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn natural_fatal_source_survives_transfer_and_back() { departure_source_scenario(Departure::TransferBack).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn natural_fatal_source_survives_real_logout() { departure_source_scenario(Departure::Logout).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn natural_fatal_source_survives_other_pilot_boarding() { departure_source_scenario(Departure::GuestBoard).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn repacked_same_id_rejects_old_source_and_accepts_new_life() { departure_source_scenario(Departure::RepackAba).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn award_before_repackage_keeps_committed_receipt() { departure_source_scenario(Departure::AwardBeforeRepack).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn repackage_before_award_refuses_old_life() { departure_source_scenario(Departure::RepackBeforeAward).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn award_before_source_loss_preserves_recovered_count() { departure_source_scenario(Departure::AwardBeforeSourceLoss).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn source_loss_before_award_rejects_dead_life() { departure_source_scenario(Departure::SourceLossBeforeAward).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn award_before_guest_transfer_keeps_original_lifetime() { departure_source_scenario(Departure::AwardBeforeGuestTransfer).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn guest_transfer_before_award_keeps_original_lifetime() { departure_source_scenario(Departure::GuestTransferBeforeAward).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn legal_nested_hull_loss_ends_old_source_lifetime() { departure_source_scenario(Departure::NestedDestroyed).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn reload_source_ancestor_overlaps_award_hull() { departure_source_scenario(Departure::ReloadOverlap).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn award_above_999_survives_rpc_reentry_and_cold_load() { departure_source_scenario(Departure::CounterReentry).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn capsule_attacker_receives_killmark() { departure_source_scenario(Departure::CapsuleSource).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn rookie_attacker_receives_killmark() { departure_source_scenario(Departure::RookieSource).await; }

#[derive(Clone, Copy)]
enum Departure { Dock, DockBoard, SpaceBoard, Jump, Transfer, TransferBack, Logout, GuestBoard, RepackAba, AwardBeforeRepack, RepackBeforeAward, AwardBeforeSourceLoss, SourceLossBeforeAward, AwardBeforeGuestTransfer, GuestTransferBeforeAward, NestedDestroyed, ReloadOverlap, CounterReentry, CapsuleSource, RookieSource }

async fn race_loss_against<F>(
    db: &Db, world: &Arc<World>, system: i64, source: i64,
    snapshot: Arc<crate::space::combat::FirstLethalSnapshot>, new: [f64; 3], award_first: bool, other: F,
) -> Option<crate::services::ship::killmarks::KillmarkReceipt>
where F: Future<Output = Result<(), CallError>> {
    let config = crate::tests::database::test_database().to_pg_config().unwrap();
    let (mut client, connection) = config.connect(tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move { connection.await.unwrap(); });
    let holder = client.transaction().await.unwrap();
    holder.query_one("SELECT item_id FROM game.items WHERE item_id=$1 FOR UPDATE", &[&source]).await.unwrap();
    let blocker: i32 = holder.query_one("SELECT pg_backend_pid() AS pid", &[]).await.unwrap().get("pid");
    let loss = settle_loss(db.clone(), world.clone(), system, snapshot.clone(), new);
    tokio::pin!(loss, other);
    if award_first {
        tokio::select! {
            _ = crate::dao::items::parent_locks::tests::wait_blocked(db, blocker) => {}
            result = &mut loss => panic!("loss completed before lock barrier: {result:?}"),
        }
    } else {
        tokio::select! {
            _ = crate::dao::items::parent_locks::tests::wait_blocked(db, blocker) => {}
            result = &mut other => panic!("competing operation completed before lock barrier: {result:?}"),
        }
    }
    let pending = if award_first {
        let (ship, token, generation) = (snapshot.item_id, snapshot.token, snapshot.generation);
        Some(world.with(system, move |s| s.player_loss_context(ship, token, generation)).await.flatten().expect("pending loss"))
    } else { None };
    let (loss, other, ()) = tokio::join!(&mut loss, &mut other, async move { holder.commit().await.unwrap() });
    loss.unwrap();
    other.unwrap();
    pending.and_then(|context| infinity_core::poison::lock_or_exit(context.prepared.lock()).as_ref().map(|prepared| prepared.killmark.clone()))
}

async fn departure_source_scenario(departure: Departure) {
    let excluded = excluded_groups();
    let host_selector = matches!(departure, Departure::GuestBoard | Departure::AwardBeforeGuestTransfer | Departure::GuestTransferBeforeAward | Departure::NestedDestroyed).then_some(crate::services::ship::transition_fixture::maintenance_host_type as fn(&infinity_sde::Sde) -> (i32, f64));
    let mut f = Fixture::real_system_with_station(&excluded, host_selector, matches!(departure, Departure::Jump)).await;
    let root = std::env::temp_dir().join(format!("killmark-dock-{}", crate::handshake::random_u64()));
    let mut recovery_space = None;
    let mut counter_offline = false;
    let mut carried = None;
    let result = crate::tests::catch_scenario(async {
        let (victim, victim_ship) = f.add_pilot().await;
        let guest = if matches!(departure, Departure::GuestBoard | Departure::AwardBeforeGuestTransfer | Departure::GuestTransferBeforeAward | Departure::NestedDestroyed) { Some(f.add_pilot().await) } else { None };
        let next_victim = if matches!(departure, Departure::RepackAba | Departure::AwardBeforeSourceLoss | Departure::SourceLossBeforeAward) { Some(f.add_pilot().await) } else { None };
        let mut recovery_victims = Vec::new();
        if matches!(departure, Departure::AwardBeforeSourceLoss) {
            for _ in 0..3 { recovery_victims.push(f.add_pilot().await); }
        }
        let corps: Vec<_> = f.sde.npc_corporations.iter().filter(|corp| corp.corporation_id > 0).take(2).map(|corp| corp.corporation_id).collect();
        assert_eq!(corps.len(), 2);
        let station = f.sde.map.stations().find(|station| station.solar_system_id == Some(f.system)
            && f.sde.map.celestial(station.station_id).is_some_and(|c| c.x.is_some() && c.y.is_some() && c.z.is_some())).unwrap().station_id;
        let kind = f.world.ball(f.system, f.ship).await.unwrap().type_id;
        assert!(!excluded.contains(&f.sde.types.get(kind).unwrap().group_id.unwrap()));
        let mut ids = vec![f.ship, victim_ship];
        ids.extend(guest.or(next_victim).map(|(_, ship)| ship));
        ids.extend(recovery_victims.iter().map(|(_, ship)| *ship));
        f.db.transaction(|tx, _: &mut ()| { let ids = ids.clone(); Box::pin(async move {
            infinity_storage::dao::items::ship_assembly::begin_new(tx, &ids).await
        }) }, |(), ()| async move { Ok(()) }).await.unwrap();
        for (ship, owner, corp) in [(f.ship, f.owner, corps[0]), (victim_ship, victim, corps[1])].into_iter()
            .chain(guest.map(|(owner, ship)| (ship, owner, corps[0])))
            .chain(next_victim.map(|(owner, ship)| (ship, owner, corps[1])))
            .chain(recovery_victims.iter().map(|&(owner, ship)| (ship, owner, corps[1]))) {
            f.db.execute("UPDATE game.characters SET corporation_id=$2 WHERE character_id=$1", &[&owner, &corp]).await.unwrap();
            let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: kind, owner_id: owner, corporation_id: corp, alliance_id: -1, pos: [0.0; 3] };
            let prepared = crate::services::ship::balls::piloted(&f.db, f.sde.clone(), &row, owner, 0.0).await.unwrap();
            f.world.with(f.system, move |s| { s.take(ship); prepared.install(s, |s, ball| s.add_ship(ball)); }).await.unwrap();
        }
        let source_ship = f.ship;
        let owner = f.owner;
        let overlap = if matches!(departure, Departure::ReloadOverlap) {
            use infinity_core::consts::{FLAG_CARGO, FLAG_FITTING_FIRST, GROUP_CARGO_CONTAINER};
            let container_type = f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.group_id == Some(GROUP_CARGO_CONTAINER)
                && ty.volume.is_some_and(|volume| volume.is_finite() && volume > 0.0)).expect("published cargo container").type_id;
            let (module_type, charge_type) = crate::services::combat::targeting_charges::tests::compatible_ammunition(&f.sde);
            let sql = "INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,$5,$6) RETURNING item_id";
            let container: i64 = f.db.query_one(sql, &[&container_type, &owner, &source_ship, &FLAG_CARGO, &1_i64, &true]).await.unwrap().get("item_id");
            let stack: i64 = f.db.query_one(sql, &[&charge_type, &owner, &container, &FLAG_CARGO, &5_i64, &false]).await.unwrap().get("item_id");
            let module: i64 = f.db.query_one(sql, &[&module_type, &victim, &victim_ship, &FLAG_FITTING_FIRST, &1_i64, &true]).await.unwrap().get("item_id");
            let reload = infinity_storage::dao::items::pending_reloads::insert(&f.db, victim, victim_ship, module, FLAG_FITTING_FIRST, charge_type, 1, FLAG_CARGO, container, None).await.unwrap();
            Some((container, container_type, stack, charge_type, reload))
        } else { None };
        f.client.session.apply(vec![("userid", marshal::Value::Int(f.account)), ("corpid", marshal::Value::Int(corps[0])), ("solarsystemid2", marshal::Value::Int(f.system))]);
        let system = f.sde.map.system(f.system).unwrap();
        infinity_storage::dao::characters::ship::location(&f.db, owner, f.system, system.constellation_id.unwrap(), system.region_id.unwrap()).await.unwrap();
        f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
        let (source_ship, source_kind) = if matches!(departure, Departure::CapsuleSource | Departure::RookieSource) {
            let source_kind = if matches!(departure, Departure::CapsuleSource) { infinity_core::consts::TYPE_CAPSULE } else {
                f.sde.characters.race(1).and_then(|race| race.ship_type_id).unwrap_or(infinity_core::consts::FALLBACK_ROOKIE_SHIP)
            };
            assert_eq!(f.sde.types.get(source_kind).unwrap().published, Some(true));
            let identity = infinity_service::identity::Identity { char_id: owner, ship_id: Some(source_ship), corp_id: corps[0], station_id: None, system_id: Some(f.system) };
            crate::services::ship::transition_fixture::dock_at_station(&mut f.client, &identity, f.system, station, source_ship).await;
            f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
            let replacement = crate::services::fitting::ship::gm_create_ship(&mut f.client, owner, source_kind).await.unwrap();
            let levels = infinity_social::skills::requirements::requirements(&f.sde, source_kind).filter(|&(_, level)| level > 0).collect();
            crate::services::skills::gm::apply(&mut f.client, owner, infinity_social::skills::gm::Change::Set(levels)).await.unwrap();
            crate::space::session_change::test_support::wait_for_ship_change().await;
            crate::services::ship::transition_fixture::board_call(&mut f.client, replacement, marshal::Value::Int(source_ship)).await.unwrap();
            let call = infinity_service::call::Call { request: None, service: "ship", method: "Undock", args: &[], kwargs: &marshal::Value::None, bound: false, bind_params: None };
            crate::services::dispatch(&mut f.client, &call).await.unwrap();
            assert_eq!(infinity_storage::dao::characters::selection::ship_id(&f.db, owner).await.unwrap(), Some(replacement));
            assert_eq!(f.world.with(f.system, move |s| s.pilot_ball(owner).map(|ball| ball.id)).await.flatten(), Some(replacement));
            (replacement, source_kind)
        } else { (source_ship, kind) };
        let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
        f.client.notify_tx = sender.clone();
        f.world.register_pilot(owner, sender);
        f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
        crate::services::tests::fixture::start_killmark_host(&root, &f.db, &f.sde, &f.world).await;
        let life = Some(infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap().assembly.unwrap());
        let observer = if matches!(departure, Departure::CounterReentry) {
            crate::services::ship::appearance::gm::change(&f.db, &f.world, &f.sde, infinity_core::consts::GM_ROLES,
                crate::services::ship::appearance::gm::Target::Item(source_ship), crate::services::ship::appearance::gm::Change::Kills(1_i64 << 40)).await.unwrap();
            let dirt = f.world.ball(f.system, source_ship).await.unwrap().slim.into_iter().find(|(key, _)| *key == "dirtTime").map(|(_, value)| value);
            let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
            f.world.observe(f.system, owner, source_ship, sender).await.unwrap();
            while events.try_recv().is_ok() {}
            Some((dirt, events))
        } else { None };
        let (snapshot, new) = f.world.with(f.system, move |s| {
            let facts = s.prepare_combat_source(source_ship, None, None, None,
                infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
                move |s| s.pilot_ball(owner).is_some_and(|ball| ball.id == source_ship)).unwrap();
            assert_eq!(facts.controller_assembly_id, life);
            let outcome = s.apply_damage(victim_ship, [1e30; 4], DamageSource {
                attacker_id: Some(owner), attacker_ball_id: Some(source_ship), source_ship_id: Some(source_ship),
                source_ship_type: Some(source_kind), facts: Some(facts), ..Default::default()
            }, false).unwrap().unwrap();
            (outcome.first_lethal.unwrap(), outcome.new)
        }).await.unwrap();
        let mut old_sources = Vec::new();
        for &(_, target) in recovery_victims.iter().take(2) {
            old_sources.push(f.world.with(f.system, move |s| {
                let facts = s.prepare_combat_source(source_ship, None, None, None,
                    infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
                    move |s| s.pilot_ball(owner).is_some_and(|ball| ball.id == source_ship)).unwrap();
                assert_eq!(facts.controller_assembly_id, life);
                let outcome = s.apply_damage(target, [1e30; 4], DamageSource {
                    attacker_id: Some(owner), attacker_ball_id: Some(source_ship), source_ship_id: Some(source_ship),
                    source_ship_type: Some(kind), facts: Some(facts), ..Default::default()
                }, false).unwrap().unwrap();
                (outcome.first_lethal.unwrap(), outcome.new)
            }).await.unwrap());
        }
        let replacement = match departure {
            Departure::Dock | Departure::DockBoard | Departure::RepackAba | Departure::AwardBeforeRepack | Departure::RepackBeforeAward => {
                let identity = infinity_service::identity::Identity { char_id: owner, ship_id: Some(source_ship), corp_id: corps[0], station_id: None, system_id: Some(f.system) };
                crate::services::ship::transition_fixture::dock_at_station(&mut f.client, &identity, f.system, station, source_ship).await;
                assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap().hull.location_id, station);
                if matches!(departure, Departure::DockBoard | Departure::RepackAba | Departure::AwardBeforeRepack | Departure::RepackBeforeAward) {
                    f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
                    let replacement = crate::services::fitting::ship::gm_create_ship(&mut f.client, owner, infinity_core::consts::TYPE_CAPSULE).await.unwrap();
                    crate::space::session_change::test_support::wait_for_ship_change().await;
                    crate::services::ship::transition_fixture::board_call(&mut f.client, replacement, marshal::Value::Int(source_ship)).await.unwrap();
                    if matches!(departure, Departure::RepackAba) {
                        repackage(&mut f.client, source_ship, station).await.unwrap();
                        let old = f.db.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&source_ship]).await.unwrap();
                        assert!(old.get::<_, Option<i64>>("ship_assembly_id").is_none());
                        assert_eq!(crate::services::fitting::ship::assemble_ships(&mut f.client, vec![source_ship], None).await.unwrap(), vec![source_ship]);
                        let fresh = infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap();
                        assert_ne!(fresh.assembly.unwrap(), life.unwrap());
                        assert_eq!(fresh.player_kills, 0);
                    }
                    Some(replacement)
                } else { None }
            }
            Departure::SpaceBoard => {
                let levels = infinity_social::skills::requirements::requirements(&f.sde, kind).filter(|&(_, level)| level > 0).collect();
                crate::services::skills::gm::apply(&mut f.client, owner, infinity_social::skills::gm::Change::Set(levels)).await.unwrap();
                let replacement = crate::services::fitting::ship::gm_spawn_ship(&mut f.client, kind).await.unwrap();
                crate::space::session_change::test_support::wait_for_ship_change().await;
                crate::services::ship::transition_fixture::board_call(&mut f.client, replacement, marshal::Value::Int(source_ship)).await.unwrap();
                let original = f.world.ball(f.system, source_ship).await.unwrap();
                assert!(original.char_id.is_none());
                Some(replacement)
            }
            Departure::Jump => {
                let (from, to, _, destination) = crate::services::drones::tests::fixture::gate_pairs(&f.sde)
                    .find(|(_, _, source, _)| *source == f.system).expect("origin SDE gate pair");
                crate::services::ship::transition_fixture::approach_station(&f.world, f.system, from, source_ship,
                    crate::services::ship::transition_fixture::APPROACH_CLEARANCE).await;
                crate::services::ship::transition_fixture::jump(&mut f.client, from, to).await.unwrap();
                assert_eq!(f.client.session.int("solarsystemid"), Some(destination));
                assert_eq!(f.world.with(destination, move |s| s.ship_assembly(source_ship)).await.flatten(), life);
                None
            }
            Departure::Transfer | Departure::TransferBack => {
                let destination = f.sde.map.systems().find(|s| s.solar_system_id != f.system && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().solar_system_id;
                crate::services::ship::transition_fixture::transfer(&mut f.client, destination, [0.0; 3]).await.unwrap();
                assert_eq!(f.client.session.int("solarsystemid"), Some(destination));
                assert_eq!(f.world.with(destination, move |s| s.ship_assembly(source_ship)).await.flatten(), life);
                if matches!(departure, Departure::TransferBack) {
                    crate::services::ship::transition_fixture::transfer(&mut f.client, f.system, [0.0; 3]).await.unwrap();
                    assert_eq!(f.client.session.int("solarsystemid"), Some(f.system));
                    assert_eq!(f.world.with(f.system, move |s| s.ship_assembly(source_ship)).await.flatten(), life);
                }
                None
            }
            Departure::Logout => {
                f.client.leave_world().await.unwrap();
                assert!(f.world.ball(f.system, source_ship).await.is_none());
                assert!(f.world.online_session(owner).is_none());
                None
            }
            Departure::GuestBoard | Departure::AwardBeforeGuestTransfer | Departure::GuestTransferBeforeAward | Departure::NestedDestroyed => {
                let (guest_owner, guest_ship) = guest.unwrap();
                let (host_kind, capacity) = crate::services::ship::transition_fixture::maintenance_host_type(&f.sde);
                let hull = f.sde.types.get(kind).unwrap();
                assert!(hull.volume.is_some_and(|volume| volume > 0.0 && volume <= capacity));
                assert!(crate::services::inventory::holds::accepts(&f.sde, infinity_core::consts::FLAG_SHIP_HANGAR, kind));
                let radius = f64::from(f.world.ball(f.system, source_ship).await.unwrap().radius);
                let host = crate::services::ship::transition_fixture::install_maintenance_host(&f, guest_owner, corps[0], host_kind, radius).await;
                crate::services::ship::transition_fixture::approach_station(&f.world, f.system, station, host,
                    crate::services::ship::transition_fixture::APPROACH_CLEARANCE).await;
                crate::services::ship::transition_fixture::approach_station(&f.world, f.system, host, source_ship,
                    crate::services::ship::transition_fixture::APPROACH_CLEARANCE).await;
                f.world.observe(f.system, f.client.login.client_id, source_ship, f.client.destiny_tx.clone()).await.unwrap();
                let params = marshal::Value::tuple([marshal::Value::Int(f.system), marshal::Value::Int(infinity_core::consts::GROUP_SOLAR_SYSTEM)]);
                let args = [marshal::Value::Int(host)];
                let call = infinity_service::call::Call { request: None, service: "ship", method: "StoreVessel", args: &args, kwargs: &marshal::Value::None, bound: true, bind_params: Some(&params) };
                crate::services::dispatch(&mut f.client, &call).await.unwrap();
                let replacement = f.client.session.int("shipid").unwrap();
                assert_ne!(replacement, source_ship);
                let stored = infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap();
                assert_eq!((stored.hull.owner_id, stored.hull.location_id, stored.assembly), (owner, host, life));
                if matches!(departure, Departure::NestedDestroyed) {
                    let token = crate::services::tests::fixture::carried_clone(&f.db, &f.sde, guest_owner, source_ship).await;
                    carried = Some(token);
                    let before = crate::services::tests::fixture::carried_snapshot(&f.db, token).await;
                    let outcome = apply_damage_guarded(&f.db, &f.world, f.system, host, [0.0; 4], DamageSource {
                        force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default()
                    }, true, |_| true).await.unwrap().unwrap();
                    assert!(outcome.lethal);
                    crate::services::tests::fixture::assert_consumed(&before, &crate::services::tests::fixture::carried_snapshot(&f.db, token).await, owner, None, token.implant_type, source_ship);
                    assert!(f.db.query_opt("SELECT 1 FROM game.items WHERE item_id=$1", &[&source_ship]).await.unwrap().is_none());
                    settle_loss(f.db.clone(), f.world.clone(), f.system, snapshot.clone(), new).await.unwrap();
                    assert!(f.db.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&source_ship]).await.unwrap().is_none());
                    assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
                    return;
                }
                let login = crate::handshake::Login { user_id: f.account, user_name: "fixture".into(), role: 0, client_id: guest_owner, session_id: guest_owner, language_id: "EN".into() };
                let (_listener, _peer, mut other) = crate::services::tests::connected_client(f.db.clone(), f.sde.clone(), f.world.clone(), Arc::new(infinity_config::Config::default()), login).await;
                other.session.apply(vec![("userid", marshal::Value::Int(f.account)), ("charid", marshal::Value::Int(guest_owner)),
                    ("corpid", marshal::Value::Int(corps[0])), ("shipid", marshal::Value::Int(guest_ship)),
                    ("solarsystemid", marshal::Value::Int(f.system)), ("solarsystemid2", marshal::Value::Int(f.system))]);
                let system = f.sde.map.system(f.system).unwrap();
                infinity_storage::dao::characters::ship::location(&f.db, guest_owner, f.system, system.constellation_id.unwrap(), system.region_id.unwrap()).await.unwrap();
                f.world.register_pilot(guest_owner, other.notify_tx.clone());
                f.world.set_online_session(guest_owner, infinity_core::session::OnlineSession::from_session(&other.session));
                crate::services::ship::transition_fixture::approach_station(&f.world, f.system, host, guest_ship,
                    crate::services::ship::transition_fixture::APPROACH_CLEARANCE).await;
                f.world.observe(f.system, guest_owner, guest_ship, other.destiny_tx.clone()).await.unwrap();
                let levels = infinity_social::skills::requirements::requirements(&f.sde, kind).filter(|&(_, level)| level > 0).collect();
                crate::services::skills::gm::apply(&mut other, guest_owner, infinity_social::skills::gm::Change::Set(levels)).await.unwrap();
                let args = [marshal::Value::Int(host), marshal::Value::Int(source_ship)];
                let call = infinity_service::call::Call { request: None, service: "ship", method: "BoardStoredShip", args: &args, kwargs: &marshal::Value::None, bound: true, bind_params: Some(&params) };
                if matches!(departure, Departure::AwardBeforeGuestTransfer | Departure::GuestTransferBeforeAward) {
                    let (db, world, system) = (f.db.clone(), f.world.clone(), f.system);
                    let operation = async { crate::services::dispatch(&mut other, &call).await.map(|_| ()) };
                    let receipt = race_loss_against(&db, &world, system, source_ship, snapshot.clone(), new,
                        matches!(departure, Departure::AwardBeforeGuestTransfer), operation).await;
                    if matches!(departure, Departure::AwardBeforeGuestTransfer) {
                        assert_eq!(receipt.unwrap().award, crate::services::ship::killmarks::Award::Applied { before: 0, after: 1 });
                    } else { assert!(receipt.is_none()); }
                    let current = infinity_storage::dao::items::ship_appearance::load(&db, source_ship).await.unwrap().unwrap();
                    assert_eq!((current.hull.owner_id, current.assembly, current.player_kills), (guest_owner, life, 1));
                    assert_eq!(other.session.int("shipid"), Some(source_ship));
                    assert_eq!(world.with(system, move |s| s.ship_assembly(source_ship)).await.flatten(), life);
                    assert_eq!(crate::db::outbox::tests::events(&db, "LossSettled", victim).await.len(), 1);
                    return;
                }
                crate::services::dispatch(&mut other, &call).await.unwrap();
                assert_eq!(other.session.int("shipid"), Some(source_ship));
                assert_eq!(infinity_storage::dao::characters::selection::ship_id(&f.db, guest_owner).await.unwrap(), Some(source_ship));
                assert_eq!(f.world.with(f.system, move |s| (s.ball(source_ship).and_then(|ball| ball.char_id), s.ship_assembly(source_ship))).await.unwrap(), (Some(guest_owner), life));
                assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap().hull.owner_id, guest_owner);
                Some(replacement)
            }
            Departure::AwardBeforeSourceLoss | Departure::SourceLossBeforeAward | Departure::ReloadOverlap | Departure::CounterReentry | Departure::CapsuleSource | Departure::RookieSource => None,
        };
        if let Some(replacement) = replacement {
            assert_eq!(infinity_storage::dao::characters::selection::ship_id(&f.db, owner).await.unwrap(), Some(replacement));
        }
        if matches!(departure, Departure::AwardBeforeSourceLoss | Departure::SourceLossBeforeAward) {
            let (killer, killer_ship) = next_victim.unwrap();
            let facts = f.world.with(f.system, move |s| s.prepare_combat_source(killer_ship, None, None, None,
                infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
                move |s| s.pilot_ball(killer).is_some_and(|ball| ball.id == killer_ship))).await.unwrap().unwrap();
            let (db, world, system) = (f.db.clone(), f.world.clone(), f.system);
            let other_db = db.clone(); let other_world = world.clone();
            let other = async move {
                let result = apply_damage_guarded(&other_db, &other_world, system, source_ship, [1e30; 4], DamageSource {
                    attacker_id: Some(killer), attacker_ball_id: Some(killer_ship), source_ship_id: Some(killer_ship),
                    source_ship_type: Some(kind), facts: Some(facts), ..Default::default()
                }, false, |_| true).await?.expect("source-loss outcome");
                assert!(result.lethal);
                Ok(())
            };
            let receipt = race_loss_against(&db, &world, system, source_ship, snapshot, new,
                matches!(departure, Departure::AwardBeforeSourceLoss), other).await;
            if matches!(departure, Departure::AwardBeforeSourceLoss) {
                assert_eq!(receipt.unwrap().award, crate::services::ship::killmarks::Award::Applied { before: 0, after: 1 });
            } else { assert!(receipt.is_none()); }
            let group = infinity_storage::dao::repairable_ship::list_owned(&f.db, owner).await.unwrap().into_iter()
                .find(|selection| selection.group.shape.item.get() == source_ship).unwrap();
            assert_eq!(group.group.shape.assembly, life);
            let escrow = f.db.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&source_ship]).await.unwrap();
            assert!(escrow.get::<_, Option<i64>>("ship_assembly_id").is_none());
            let count: i64 = f.db.query_opt("SELECT player_kills FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&source_ship]).await.unwrap().map_or(0, |row| row.get("player_kills"));
            assert_eq!(count, if matches!(departure, Departure::AwardBeforeSourceLoss) { 1 } else { 0 });
            assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
            assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", owner).await.len(), 1);
            if matches!(departure, Departure::AwardBeforeSourceLoss) {
                let destroyed = std::iter::from_fn(|| notices.try_recv().ok())
                    .find_map(|(event, args)| (event == "__ship_destroyed" && args.first().and_then(marshal::Value::as_int) == Some(source_ship)).then_some(args))
                    .expect("committed source loss notification");
                let capsule = destroyed[4].as_int().unwrap();
                assert_ne!(capsule, source_ship);
                crate::services::ship_destroyed(&mut f.client, &destroyed).await.unwrap();
                assert_eq!(f.client.session.int("shipid"), Some(capsule));
                assert_eq!(infinity_storage::dao::characters::selection::ship_id(&f.db, owner).await.unwrap(), Some(capsule));
                assert_eq!(f.world.online_session(owner).unwrap().ship_id, Some(capsule));
                assert_eq!(f.world.with(f.system, move |s| s.pilot_ball(owner).map(|ball| ball.id)).await.flatten(), Some(capsule));
                let (old_snapshot, old_new) = old_sources.remove(0);
                settle_loss(f.db.clone(), f.world.clone(), f.system, old_snapshot, old_new).await.unwrap();
                assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", recovery_victims[0].0).await.len(), 1);
                let count: i64 = f.db.query_one("SELECT player_kills FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&source_ship]).await.unwrap().get("player_kills");
                assert_eq!(count, 1);
                let member = group.items.iter().find(|member| member.item.get() == source_ship).unwrap();
                let restored = purchase_and_withdraw(&mut f, owner, group.group.id, member.id).await;
                assert_ne!(restored, source_ship);
                assert!(f.db.query_opt("SELECT 1 FROM game.items WHERE item_id=$1", &[&source_ship]).await.unwrap().is_none());
                let appearance = infinity_storage::dao::items::ship_appearance::load(&f.db, restored).await.unwrap().unwrap();
                assert_eq!(appearance.player_kills, 1);
                assert_ne!(appearance.assembly.unwrap(), life.unwrap());
                let (old_snapshot, old_new) = old_sources.remove(0);
                settle_loss(f.db.clone(), f.world.clone(), f.system, old_snapshot, old_new).await.unwrap();
                assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", recovery_victims[1].0).await.len(), 1);
                assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, restored).await.unwrap().unwrap().player_kills, 1);
                assert!(f.db.query_opt("SELECT 1 FROM game.items WHERE item_id=$1", &[&source_ship]).await.unwrap().is_none());

                let destination_station = group.group.destination_station;
                let destination_system = f.sde.map.stations().find(|station| station.station_id == destination_station).unwrap().solar_system_id.unwrap();
                recovery_space = Some((destination_system, capsule, restored));
                if destination_system != f.system {
                    crate::services::ship::transition_fixture::transfer(&mut f.client, destination_system, [0.0; 3]).await.unwrap();
                }
                let identity = infinity_service::identity::Identity { char_id: owner, ship_id: Some(capsule), corp_id: corps[0], station_id: None, system_id: Some(destination_system) };
                crate::services::ship::transition_fixture::dock_at_station(&mut f.client, &identity, destination_system, destination_station, capsule).await;
                f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
                let levels = infinity_social::skills::requirements::requirements(&f.sde, kind).filter(|&(_, level)| level > 0).collect();
                crate::services::skills::gm::apply(&mut f.client, owner, infinity_social::skills::gm::Change::Set(levels)).await.unwrap();
                crate::space::session_change::test_support::wait_for_ship_change().await;
                crate::services::ship::transition_fixture::board_call(&mut f.client, restored, marshal::Value::Int(capsule)).await.unwrap();
                assert_eq!(infinity_storage::dao::characters::selection::ship_id(&f.db, owner).await.unwrap(), Some(restored));
                let call = infinity_service::call::Call { request: None, service: "ship", method: "Undock", args: &[], kwargs: &marshal::Value::None, bound: false, bind_params: None };
                crate::services::dispatch(&mut f.client, &call).await.unwrap();
                if destination_system != f.system {
                    crate::services::ship::transition_fixture::transfer(&mut f.client, f.system, [0.0; 3]).await.unwrap();
                }
                assert_eq!(f.client.session.int("shipid"), Some(restored));
                assert_eq!(f.world.online_session(owner).unwrap().ship_id, Some(restored));
                let restored_life = appearance.assembly.unwrap();
                let (fresh_victim, fresh_ship) = recovery_victims[2];
                let facts = f.world.with(f.system, move |s| {
                    assert_eq!(s.pilot_ball(owner).map(|ball| ball.id), Some(restored));
                    s.prepare_combat_source(restored, None, None, None,
                        infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
                        move |s| s.pilot_ball(owner).is_some_and(|ball| ball.id == restored)).unwrap()
                }).await.unwrap();
                assert_eq!(facts.controller_assembly_id, Some(restored_life));
                let outcome = apply_damage_guarded(&f.db, &f.world, f.system, fresh_ship, [1e30; 4], DamageSource {
                    attacker_id: Some(owner), attacker_ball_id: Some(restored), source_ship_id: Some(restored),
                    source_ship_type: Some(kind), facts: Some(facts), ..Default::default()
                }, false, |_| true).await.unwrap().unwrap();
                assert!(outcome.lethal);
                assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, restored).await.unwrap().unwrap().player_kills, 2);
                assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", fresh_victim).await.len(), 1);
            }
            return;
        }
        if matches!(departure, Departure::AwardBeforeRepack | Departure::RepackBeforeAward) {
            let (db, world, system) = (f.db.clone(), f.world.clone(), f.system);
            let other = repackage(&mut f.client, source_ship, station);
            let receipt = race_loss_against(&db, &world, system, source_ship, snapshot, new,
                matches!(departure, Departure::AwardBeforeRepack), other).await;
            if matches!(departure, Departure::AwardBeforeRepack) {
                assert_eq!(receipt.unwrap().award, crate::services::ship::killmarks::Award::Applied { before: 0, after: 1 });
            } else { assert!(receipt.is_none()); }
            let row = f.db.query_one("SELECT singleton,ship_assembly_id FROM game.items WHERE item_id=$1", &[&source_ship]).await.unwrap();
            assert!(!row.get::<_, bool>("singleton") && row.get::<_, Option<i64>>("ship_assembly_id").is_none());
            assert!(f.db.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&source_ship]).await.unwrap().is_none());
            assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
            return;
        }
        settle_loss(f.db.clone(), f.world.clone(), f.system, snapshot, new).await.unwrap();
        let count = infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap().player_kills;
        assert_eq!(count, if matches!(departure, Departure::RepackAba) { 0 } else if matches!(departure, Departure::CounterReentry) { (1_i64 << 40) + 1 } else { 1 });
        if let Some(replacement) = replacement { assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, replacement).await.unwrap().unwrap().player_kills, 0); }
        if let Some((_, guest_ship)) = guest {
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, guest_ship).await.unwrap().unwrap().player_kills, 0);
        }
        assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
        if matches!(departure, Departure::CapsuleSource | Departure::RookieSource) {
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, f.ship).await.unwrap().unwrap().player_kills, 0);
        }
        if let Some((dirt, mut events)) = observer {
            let ball = f.world.ball(f.system, source_ship).await.unwrap();
            assert_eq!(ball.slim.iter().find(|(key, _)| *key == "kills").and_then(|(_, value)| value.as_int()), Some((1_i64 << 40) + 1));
            assert_eq!(ball.slim.iter().find(|(key, _)| *key == "dirtTime").map(|(_, value)| value.clone()), dirt);
            assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|delivery| match delivery {
                crate::space::SceneDelivery::Destiny(batch) => batch.events().iter().any(|event| event.items().and_then(|p| p.get(1)).and_then(marshal::Value::items)
                    .and_then(|call| call.first()).and_then(marshal::Value::as_text).is_some_and(|name| name == "OnSlimItemChange")),
                crate::space::SceneDelivery::Notify { .. } => false,
            }));
            let args = [marshal::Value::Int(source_ship)];
            let call = infinity_service::call::Call { request: None, service: "shipKillCounter", method: "GetItemKillCountPlayer", args: &args, kwargs: &marshal::Value::None, bound: false, bind_params: None };
            let wire = marshal::dumps(&crate::services::dispatch(&mut f.client, &call).await.unwrap());
            assert_eq!((wire[5], marshal::loads(&wire).unwrap().as_int()), (marshal::tag::LONG, Some((1_i64 << 40) + 1)));
            let destination = f.sde.map.systems().find(|s| s.solar_system_id != f.system && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().solar_system_id;
            crate::services::ship::transition_fixture::transfer(&mut f.client, destination, [0.0; 3]).await.unwrap();
            assert_eq!(f.world.with(destination, move |s| s.ship_assembly(source_ship)).await.flatten(), life);
            assert_eq!(crate::services::dispatch(&mut f.client, &call).await.unwrap().as_int(), Some((1_i64 << 40) + 1));
            f.client.leave_world().await.unwrap();
            counter_offline = true;
            assert!(f.world.ball(destination, source_ship).await.is_none());
            assert!(f.world.online_session(owner).is_none());
            f.world.flush_positions().await.unwrap();
            let cold_world = crate::space::World::new(f.db.clone(), f.sde.clone(), 1);
            cold_world.system(destination).await.unwrap();
            let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: source_ship, type_id: kind, owner_id: owner, corporation_id: corps[0], alliance_id: -1, pos: [0.0; 3] };
            let prepared = crate::services::ship::balls::piloted(&f.db, f.sde.clone(), &row, owner, 0.0).await.unwrap();
            cold_world.with(destination, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
            assert_eq!(cold_world.with(destination, move |s| s.ship_assembly(source_ship)).await.flatten(), life);
            let cold = cold_world.ball(destination, source_ship).await.unwrap();
            assert_eq!(cold.slim.iter().find(|(key, _)| *key == "kills").and_then(|(_, value)| value.as_int()), Some((1_i64 << 40) + 1));
            cold_world.remove_ball(destination, source_ship).await;
            f.world.unobserve(owner);
        }
        if let Some((container, container_type, stack, charge_type, reload)) = overlap {
            let container_row = f.db.query_one("SELECT type_id,owner_id,location_id,quantity FROM game.items WHERE item_id=$1", &[&container]).await.unwrap();
            assert_eq!((container_row.get::<_, i32>("type_id"), container_row.get::<_, i64>("owner_id"), container_row.get::<_, i64>("location_id"), container_row.get::<_, i64>("quantity")), (container_type, owner, source_ship, 1));
            let stack_row = f.db.query_one("SELECT type_id,owner_id,location_id,quantity FROM game.items WHERE item_id=$1", &[&stack]).await.unwrap();
            assert_eq!((stack_row.get::<_, i32>("type_id"), stack_row.get::<_, i64>("owner_id"), stack_row.get::<_, i64>("location_id"), stack_row.get::<_, i64>("quantity")), (charge_type, owner, container, 5));
            assert!(f.db.query_opt("SELECT 1 FROM game.pending_reloads WHERE reload_id=$1", &[&reload]).await.unwrap().is_none());
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap().assembly, life);
        }
        if matches!(departure, Departure::RepackAba) {
            let replacement = replacement.unwrap();
            let fresh = infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap().assembly.unwrap();
            let levels = infinity_social::skills::requirements::requirements(&f.sde, kind).filter(|&(_, level)| level > 0).collect();
            crate::services::skills::gm::apply(&mut f.client, owner, infinity_social::skills::gm::Change::Set(levels)).await.unwrap();
            crate::space::session_change::test_support::wait_for_ship_change().await;
            crate::services::ship::transition_fixture::board_call(&mut f.client, source_ship, marshal::Value::Int(replacement)).await.unwrap();
            let call = infinity_service::call::Call { request: None, service: "ship", method: "Undock", args: &[], kwargs: &marshal::Value::None, bound: true, bind_params: None };
            crate::services::dispatch(&mut f.client, &call).await.unwrap();
            assert_eq!(f.client.session.int("shipid"), Some(source_ship));
            let facts = f.world.with(f.system, move |s| s.prepare_combat_source(source_ship, None, None, None,
                infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
                move |s| s.pilot_ball(owner).is_some_and(|ball| ball.id == source_ship))).await.unwrap().unwrap();
            assert_eq!(facts.controller_assembly_id, Some(fresh));
            let (new_owner, new_target) = next_victim.unwrap();
            let result = apply_damage_guarded(&f.db, &f.world, f.system, new_target, [1e30; 4], DamageSource {
                attacker_id: Some(owner), attacker_ball_id: Some(source_ship), source_ship_id: Some(source_ship),
                source_ship_type: Some(kind), facts: Some(facts), ..Default::default()
            }, false, |_| true).await.unwrap().unwrap();
            assert!(result.lethal);
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, source_ship).await.unwrap().unwrap().player_kills, 1);
            assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", new_owner).await.len(), 1);
        }
    }).await;
    if let Some(token) = carried { crate::services::tests::fixture::cleanup_carried(&f.db, token).await; }
    if let Some((system, capsule, restored)) = recovery_space {
        if system != f.system {
            f.world.remove_ball(system, capsule).await;
            f.world.remove_ball(system, restored).await;
        }
    }
    if !counter_offline && matches!(departure, Departure::Jump | Departure::Transfer | Departure::TransferBack | Departure::CounterReentry)
        && f.client.session.int("solarsystemid").is_some_and(|system| system != f.system) {
        crate::services::ship::transition_fixture::transfer(&mut f.client, f.system, [0.0; 3]).await.unwrap();
    }
    let _ = std::fs::remove_dir_all(root);
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn retained_bomb_detonates_after_launcher_docks() {
    use infinity_core::consts::{FLAG_HI_SLOT_FIRST, dogma::{ATTR_ARMOR_HP, ATTR_STRUCTURE_HP, ATTR_SHIELD_CAPACITY, ATTR_EXPLOSION_DELAY, ATTR_MAX_VELOCITY}};
    use crate::services::fit::{Fit};
    use infinity_dogma::Key;
    let excluded = excluded_groups();
    let mut f = Fixture::real_system_with_station(&excluded, None, false).await;
    let root = std::env::temp_dir().join(format!("killmark-bomb-{}", crate::handshake::random_u64()));
    let result = crate::tests::catch_scenario(async {
        let (victim, victim_ship) = f.add_pilot().await;
        let corps: Vec<_> = f.sde.npc_corporations.iter().filter(|corp| corp.corporation_id > 0).take(2).map(|corp| corp.corporation_id).collect();
        assert_eq!(corps.len(), 2);
        let station = f.sde.map.stations().find(|station| station.solar_system_id == Some(f.system)
            && f.sde.map.celestial(station.station_id).is_some_and(|c| c.x.is_some() && c.y.is_some() && c.z.is_some())).unwrap().station_id;
        let kind = f.world.ball(f.system, f.ship).await.unwrap().type_id;
        assert!(!excluded.contains(&f.sde.types.get(kind).unwrap().group_id.unwrap()));
        let ids = [f.ship, victim_ship];
        f.db.transaction(|tx, _: &mut ()| Box::pin(async move {
            infinity_storage::dao::items::ship_assembly::begin_new(tx, &ids).await
        }), |(), ()| async move { Ok(()) }).await.unwrap();
        for attr in [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP] { f.set(victim_ship, attr, 1.0).await; }
        for attr in [infinity_core::consts::dogma::ATTR_SHIELD_EM_DAMAGE_RESONANCE, infinity_core::consts::dogma::ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE,
            infinity_core::consts::dogma::ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, infinity_core::consts::dogma::ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE,
            infinity_core::consts::dogma::ATTR_ARMOR_EM_DAMAGE_RESONANCE, infinity_core::consts::dogma::ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE,
            infinity_core::consts::dogma::ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, infinity_core::consts::dogma::ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE,
            infinity_core::consts::dogma::ATTR_STRUCTURE_EM_DAMAGE_RESONANCE, infinity_core::consts::dogma::ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE,
            infinity_core::consts::dogma::ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE, infinity_core::consts::dogma::ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE] { f.set(victim_ship, attr, 1.0).await; }
        let (weapon, ammo) = crate::services::effects::tests::fixture::bomb_types(&f.sde);
        let module: i64 = f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,1,true,true) RETURNING item_id",
            &[&weapon, &f.owner, &f.ship, &FLAG_HI_SLOT_FIRST]).await.unwrap().get("item_id");
        f.db.execute("INSERT INTO game.module_charges (ship_id,flag_id,type_id,quantity) VALUES ($1,$2,$3,1)", &[&f.ship, &FLAG_HI_SLOT_FIRST, &ammo]).await.unwrap();
        for (ship, owner, corp) in [(f.ship, f.owner, corps[0]), (victim_ship, victim, corps[1])] {
            f.db.execute("UPDATE game.characters SET corporation_id=$2 WHERE character_id=$1", &[&owner, &corp]).await.unwrap();
            let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: kind, owner_id: owner, corporation_id: corp, alliance_id: -1, pos: [0.0; 3] };
            let prepared = crate::services::ship::balls::piloted(&f.db, f.sde.clone(), &row, owner, 0.0).await.unwrap();
            f.world.with(f.system, move |s| { s.take(ship); prepared.install(s, |s, ball| s.add_ship(ball)); }).await.unwrap();
        }
        let owner = f.owner;
        let ship = f.ship;
        f.client.session.apply(vec![("userid", marshal::Value::Int(f.account)), ("corpid", marshal::Value::Int(corps[0])), ("solarsystemid2", marshal::Value::Int(f.system))]);
        let system = f.sde.map.system(f.system).unwrap();
        infinity_storage::dao::characters::ship::location(&f.db, owner, f.system, system.constellation_id.unwrap(), system.region_id.unwrap()).await.unwrap();
        f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
        crate::services::tests::fixture::start_killmark_host(&root, &f.db, &f.sde, &f.world).await;
        let life = infinity_storage::dao::items::ship_appearance::load(&f.db, ship).await.unwrap().unwrap().assembly.unwrap();
        let fit = Fit::load_in_space(&f.db, &f.world, f.system, owner, ship).await.unwrap();
        let delay = fit.dogma.value(Key::Charge(module), ATTR_EXPLOSION_DELAY);
        let velocity = fit.dogma.value(Key::Charge(module), ATTR_MAX_VELOCITY);
        let raw: f64 = crate::services::combat::ATTR_DAMAGE.iter().map(|&attr| fit.dogma.value(Key::Charge(module), attr).max(0.0)).sum();
        let radius = fit.dogma.value(Key::Charge(module), infinity_core::consts::dogma::ATTR_EMP_FIELD_RANGE);
        assert!(raw > 3.0 && delay >= 3000.0 && delay <= 12000.0 && velocity > 0.0);
        assert!(crate::services::tests::fixture::publish_fitting(&f.world, f.system, owner, ship, fit).await);
        assert!(crate::space::collision::enabled(), "bomb fixture requires collisions enabled");
        let distance = velocity * infinity_core::time::ms_to_seconds(delay);
        let source_point = f.world.with(f.system, move |s| {
            let station_ball = s.sampled_ball(station)?;
            let source = s.sampled_ball(ship)?;
            let victim = s.sampled_ball(victim_ship)?;
            let offset = f64::from(station_ball.radius) + f64::from(source.radius)
                + crate::services::ship::transition_fixture::APPROACH_CLEARANCE;
            crate::services::ship::transition_fixture::approach_candidates(station_ball.pos, offset)
                .find(|&p| {
                    let target = crate::space::add(p, [0.0, 0.0, -distance]);
                    crate::services::ship::transition_fixture::pose_clear(s, &[ship, victim_ship], f64::from(source.radius), p)
                        && crate::services::ship::transition_fixture::pose_clear(s, &[ship, victim_ship], f64::from(victim.radius), target)
                        && crate::services::ship::transition_fixture::pose_clear(s, &[ship], f64::from(source.radius), p)
                        && crate::space::dist(p, target) > f64::from(source.radius) + f64::from(victim.radius)
                })
        }).await.flatten().expect("collision-clear bomb pair");
        assert!(crate::services::ship::transition_fixture::place_stopped(&f.world, f.system, ship, source_point).await);
        let point = f.world.with(f.system, move |s| {
            let source = s.sampled_ball(ship)?;
            if source.mode != crate::space::MODE_STOP || source.vel != [0.0; 3]
                || !crate::services::ship::transition_fixture::pose_clear(s, &[ship], f64::from(source.radius), source.pos) { return None; }
            let heading = s.heading(ship)?;
            Some(crate::space::add(source.pos, crate::space::scale(heading, distance)))
        }).await.flatten().expect("stopped bomb source");
        assert!(crate::services::ship::transition_fixture::place_stopped(&f.world, f.system, victim_ship, point).await);
        let geometry = f.world.with(f.system, move |s| {
            let source = s.sampled_ball(ship)?;
            let victim = s.sampled_ball(victim_ship)?;
            let heading = s.heading(ship)?;
            let terminal = crate::space::add(source.pos, crate::space::scale(heading, distance));
            Some((source.mode == crate::space::MODE_STOP && source.vel == [0.0; 3]
                    && crate::services::ship::transition_fixture::pose_clear(s, &[ship], f64::from(source.radius), source.pos),
                victim.mode == crate::space::MODE_STOP && victim.vel == [0.0; 3]
                    && crate::services::ship::transition_fixture::pose_clear(s, &[victim_ship], f64::from(victim.radius), victim.pos)
                    && crate::space::dist(source.pos, victim.pos) > f64::from(source.radius) + f64::from(victim.radius)
                    && crate::space::dist(victim.pos, terminal) < radius))
        }).await.flatten().expect("bomb pair sampled");
        assert!(geometry.0, "source must remain stopped and clear");
        assert!(geometry.1, "victim must remain stopped and inside nominal blast");
        let identity = infinity_service::identity::Identity { char_id: owner, ship_id: Some(ship), corp_id: corps[0], station_id: None, system_id: Some(f.system) };
        let cx = crate::services::combat::Ctx::from_identity(&identity, &f.db, &f.world, Some(f.system), f.client.notify_tx.clone()).unwrap();
        let mut cycle = crate::services::effects::tests::fixture::BombCycle::new(cx, module, weapon, delay);
        cycle.start().await.unwrap();
        let projectile = f.world.with(f.system, move |s| s.balls().find(|ball| ball.type_id == ammo && ball.owner_id == owner && ball.id != ship).map(|ball| ball.id)).await.flatten().expect("flying bomb");
        crate::services::ship::transition_fixture::dock_at_station(&mut f.client, &identity, f.system, station, ship).await;
        assert!(f.world.ball(f.system, projectile).await.is_some());
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if !crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.is_empty() { break; }
                assert!(f.world.after(f.system, 100).await);
            }
        }).await.expect("retained bomb settlement");
        let current = infinity_storage::dao::items::ship_appearance::load(&f.db, ship).await.unwrap().unwrap();
        assert_eq!((current.assembly, current.player_kills), (Some(life), 1));
        assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
    }).await;
    let _ = std::fs::remove_dir_all(root);
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

async fn purchase_and_withdraw(f: &mut Fixture, owner: i64, group: infinity_storage::dao::repairable_ship::RecoveryGroupId, member: infinity_storage::dao::repairable_ship::RecoveryItemId) -> i64 {
    f.db.execute("UPDATE game.characters SET balance=1000000000000 WHERE character_id=$1", &[&owner]).await.unwrap();
    let wanted = marshal::Value::Dict(vec![(marshal::Value::Int(group.get()), marshal::Value::list([marshal::Value::Int(member.get())]))]);
    let args = [wanted];
    let call = infinity_service::call::Call { request: None, service: "repairableShipMgr", method: "CallDeliveryPurchased", args: &args, kwargs: &marshal::Value::None, bound: false, bind_params: None };
    assert_eq!(crate::services::dispatch(&mut f.client, &call).await.unwrap(), marshal::Value::None);
    let delivered = infinity_core::time::filetime_now() - 2;
    f.db.execute("UPDATE game.repairable_recovery_items SET repair_completed_at=$2,paid_at=$2,delivery_completed_at=$3,withdraw_expires_at=$4 WHERE member_id=$1",
        &[&member.get(), &(delivered - 1), &delivered, &(delivered + infinity_core::consts::FILETIME_DAY)]).await.unwrap();
    let call = infinity_service::call::Call { request: None, service: "repairableShipMgr", method: "CallItemsWithdrawalRequested", args: &args, kwargs: &marshal::Value::None, bound: false, bind_params: None };
    assert_eq!(crate::services::dispatch(&mut f.client, &call).await.unwrap(), marshal::Value::None);
    infinity_storage::dao::repairable_ship::get_member(&f.db, member).await.unwrap().unwrap().withdrawn_item.unwrap().get()
}

async fn repackage(client: &mut crate::client::Client, ship: i64, station: i64) -> Result<(), CallError> {
    let args = [marshal::Value::Dict(vec![(marshal::Value::Int(station), marshal::Value::list([marshal::Value::tuple([marshal::Value::Int(ship), marshal::Value::Int(station)])]))])];
    let kwargs = marshal::Value::Dict(vec![(marshal::Value::str("destroyable"), marshal::Value::Bool(true))]);
    let call = infinity_service::call::Call { request: None, service: "repackagingSvc", method: "RepackageItems", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
    crate::services::fitting::dispatch(client, &call).await.expect("repackage dispatch").map(|_| ())
}
