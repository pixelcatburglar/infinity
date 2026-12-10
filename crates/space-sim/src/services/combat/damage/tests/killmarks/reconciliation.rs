use super::*;
use crate::services::combat::damage::reconciliation::reconcile_locked;
use crate::services::drones::tests::{resources::{delegation, fleet}, weapon_admission};
use crate::space::drone::DroneOrder;
use infinity_core::consts::{CATEGORY_SHIP, dogma::{ATTR_DRONE_BANDWIDTH, ATTR_SCAN_RESOLUTION, ATTR_MAX_RANGE, ATTR_RATE_OF_FIRE}};
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn fleet_assist_drone_credits_original_controller_hull() { delegated_scenario(ReconcileCase::Gm).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn committed_stale_victim_session_still_refreshes_original_hull() { delegated_scenario(ReconcileCase::Stale).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn committed_unknown_keeps_newer_legitimate_award() { delegated_scenario(ReconcileCase::NewAward).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn proven_rollback_keeps_pin_and_newer_count() { delegated_scenario(ReconcileCase::Rollback).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn committed_unknown_after_repack_does_not_restore_old_mark() { delegated_scenario(ReconcileCase::Repack).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn committed_unknown_after_recovery_does_not_redirect_mark() { delegated_scenario(ReconcileCase::Recovery).await; }

#[derive(Clone, Copy)]
enum ReconcileCase { Gm, Stale, NewAward, Rollback, Repack, Recovery }

async fn delegated_scenario(case: ReconcileCase) {
    let excluded = excluded_groups();
    let mut f = if matches!(case, ReconcileCase::Repack) { Fixture::real_system_with_station(&excluded, None, false).await } else { Fixture::real_system().await };
    let root = std::env::temp_dir().join(format!("killmark-drone-{}", crate::handshake::random_u64()));
    let mut loss_sources = Vec::new();
    let result = crate::tests::catch_scenario(async {
        let (delegate, delegate_ship) = f.add_pilot().await;
        let (victim, victim_ship) = f.add_pilot().await;
        loss_sources.push(victim_ship);
        let loot = if matches!(case, ReconcileCase::NewAward) {
            let kind = f.sde.types.iter().find(|ty| ty.published == Some(true)
                && ty.category_id == Some(infinity_core::consts::CATEGORY_CHARGE)
                && ty.volume.is_some_and(|volume| volume > 0.0 && volume < 1.0)).unwrap().type_id;
            Some(infinity_storage::dao::items::transfers::insert(&f.db, kind, victim, victim_ship, infinity_core::consts::FLAG_CARGO, 128).await.unwrap())
        } else { None };
        infinity_storage::dao::characters::crimewatch::set_security(&f.db, victim, infinity_config::game().crimewatch.outlaw_threshold).await.unwrap();
        let corps: Vec<_> = f.sde.npc_corporations.iter().filter(|c| c.corporation_id > 0).take(2).map(|c| c.corporation_id).collect();
        assert_eq!(corps.len(), 2);
        let hull = f.world.ball(f.system, f.ship).await.unwrap().type_id;
        let ty = f.sde.types.get(hull).unwrap();
        assert_eq!(ty.category_id, Some(CATEGORY_SHIP));
        assert!(!ty.group_id.is_some_and(|group| excluded.contains(&group)));
        let ids = [f.ship, delegate_ship, victim_ship];
        f.db.transaction(|tx, _: &mut ()| Box::pin(async move {
            infinity_storage::dao::items::ship_assembly::begin_new(tx, &ids).await
        }), |(), ()| async move { Ok(()) }).await.unwrap();
        for (ship, owner, corp) in [(f.ship, f.owner, corps[0]), (delegate_ship, delegate, corps[0]), (victim_ship, victim, corps[1])] {
            f.db.execute("UPDATE game.characters SET corporation_id=$2 WHERE character_id=$1", &[&owner, &corp]).await.unwrap();
            let cold = crate::services::crimewatch::law::LawCold::acquire(&f.world).await;
            let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: hull, owner_id: owner, corporation_id: corp, alliance_id: -1, pos: [0.0; 3] };
            let mut prepared = crate::services::ship::balls::piloted(&f.db, f.sde.clone(), &row, owner, 0.0).await.unwrap();
            crate::services::ship::balls::bind_law(&mut prepared, &f.world, &cold).await.unwrap();
            f.world.with(f.system, move |s| { s.take(ship); prepared.install(s, |s, ball| s.add_ship(ball)); }).await.unwrap();
            drop(cold);
        }
        assert!(crate::space::collision::enabled(), "assist fixture requires collisions enabled");
        let edge = f.world.with(f.system, |s| s.balls().map(|b| b.position_at(s.now_ms())[0] + f64::from(b.radius)).fold(0.0_f64, f64::max)).await.unwrap();
        for ship in [f.ship, delegate_ship, victim_ship] {
            let point = f.world.with(f.system, move |s| {
                let ball = s.sampled_ball(ship)?;
                let offset = 2.0 * f64::from(ball.radius) + crate::services::ship::transition_fixture::APPROACH_CLEARANCE;
                crate::services::ship::transition_fixture::approach_candidates([edge + offset, 0.0, 0.0], offset)
                    .find(|&point| crate::services::ship::transition_fixture::pose_clear(s, &[ship], f64::from(ball.radius), point))
            }).await.flatten().expect("collision-clear assist hull position");
            assert!(crate::services::ship::transition_fixture::place_stopped(&f.world, f.system, ship, point).await);
        }
        f.client.session.apply(vec![("corpid", marshal::Value::Int(corps[0]))]);
        crate::services::tests::fixture::start_killmark_host(&root, &f.db, &f.sde, &f.world).await;
        let drone_type = weapon_admission::drone_type(&f).unwrap();
        let (web_type, web_effect, web_name) = delegation::webifier(&f).unwrap();
        let fleet = fleet::form_fleet(&mut f.client, f.system, f.owner, f.ship, delegate, delegate_ship).await.unwrap();
        crate::services::drones::tests::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, drone_type).await;
        let drone = f.drone(drone_type, 1, true).await;
        f.set(f.ship, ATTR_DRONE_BANDWIDTH, 1_000_000.0).await;
        f.set(drone, ATTR_SCAN_RESOLUTION, 1_000_000.0).await;
        f.set(drone, ATTR_MAX_RANGE, 100_000.0).await;
        f.set(drone, ATTR_RATE_OF_FIRE, 1e12).await;
        for attr in [infinity_core::consts::dogma::ATTR_EM_DAMAGE, infinity_core::consts::dogma::ATTR_THERMAL_DAMAGE,
            infinity_core::consts::dogma::ATTR_KINETIC_DAMAGE, infinity_core::consts::dogma::ATTR_EXPLOSIVE_DAMAGE] { f.set(drone, attr, 0.0).await; }
        weapon_admission::launch(&mut f, drone).await.unwrap();
        let point = f.world.with(f.system, move |s| {
            let victim = s.sampled_ball(victim_ship)?;
            let drone_ball = s.sampled_ball(drone)?;
            let offset = f64::from(victim.radius) + f64::from(drone_ball.radius)
                + crate::services::ship::transition_fixture::APPROACH_CLEARANCE;
            crate::services::ship::transition_fixture::approach_candidates(victim.pos, offset)
                .find(|&point| crate::services::ship::transition_fixture::pose_clear(s, &[drone], f64::from(drone_ball.radius), point))
        }).await.flatten().expect("collision-clear assist drone position");
        assert!(crate::services::ship::transition_fixture::place_stopped(&f.world, f.system, drone, point).await);
        let controller = f.ship;
        let point = f.world.with(f.system, move |s| s.sample_position(controller)).await.flatten().expect("assist controller position");
        assert!(crate::services::ship::transition_fixture::place_stopped(&f.world, f.system, controller, point).await);
        let owner = f.owner;
        let geometry = f.world.with(f.system, move |s| {
            let record = s.drone(drone)?;
            let balls = [s.sampled_ball(controller)?, s.sampled_ball(delegate_ship)?, s.sampled_ball(victim_ship)?, s.sampled_ball(drone)?];
            let poses = balls.each_ref().map(|b| (b.id, b.mode, b.vel, b.old_vel, b.pos, b.radius, b.cloak, s.visible_to(owner, b.id)));
            let clear = balls.each_ref().map(|b| crate::services::ship::transition_fixture::pose_clear(s, &[b.id], f64::from(b.radius), b.pos));
            let stopped = balls.each_ref().map(|b| b.mode == crate::space::MODE_STOP && b.vel == [0.0; 3]);
            let gaps = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)].map(|(i, j)|
                crate::space::dist(balls[i].pos, balls[j].pos) - f64::from(balls[i].radius) - f64::from(balls[j].radius));
            let separate = (0..balls.len()).all(|i| (i + 1..balls.len()).all(|j|
                crate::space::dist(balls[i].pos, balls[j].pos) > f64::from(balls[i].radius) + f64::from(balls[j].radius)));
            let owner_range = crate::space::dist(balls[0].pos, balls[2].pos);
            let drone_range = crate::space::dist(balls[3].pos, balls[2].pos);
            let surface = (drone_range - f64::from(balls[3].radius) - f64::from(balls[2].radius)).max(0.0);
            let controller_matches = record.controller() == Some(controller);
            let current = s.drone_current(drone, record.order_generation());
            let max_range_valid = record.spec().max_target_range == 0.0 || drone_range <= record.spec().max_target_range;
            let valid = stopped.into_iter().zip(clear).all(|(stopped, clear)| stopped && clear) && separate
                && controller_matches && current && owner_range <= record.spec().control_range
                && max_range_valid && surface <= record.spec().optimal_range.max(0.0);
            Some((valid, (poses, clear, stopped, gaps, separate, (record.controller(), controller, controller_matches, record.order_generation(), current),
                (owner_range, record.spec().control_range), (drone_range, record.spec().max_target_range, max_range_valid),
                (surface, record.spec().optimal_range))))
        }).await.flatten().expect("assist fixture geometry");
        let (valid, (poses, clear, stopped, gaps, separate, controller_state, control, max_target, optimal)) = geometry;
        assert!(valid, "assist fixture geometry: poses={poses:?} clear={clear:?} stopped={stopped:?} gaps={gaps:?} separate={separate:?} controller/current={controller_state:?} control(distance,limit)={control:?} target(distance,limit,valid)={max_target:?} optimal(surface,limit)={optimal:?}");
        delegation::command(&mut f, "CmdAssist", &[marshal::Value::Int(delegate), marshal::Value::list([marshal::Value::Int(drone)])]).await.unwrap();
        let module = delegation::prepare_webifier(&f, delegate, delegate_ship, web_type, &web_effect).await.unwrap();
        let args = [marshal::Value::Int(module), marshal::Value::str(&web_name), marshal::Value::Int(victim_ship), marshal::Value::Int(0)];
        let kwargs = marshal::Value::Dict(vec![]);
        f.client.session.apply(vec![("charid", marshal::Value::Int(delegate)), ("shipid", marshal::Value::Int(delegate_ship))]);
        crate::services::crimewatch::safety::prime(&f.db, delegate).await.unwrap();
        assert!(delegation::activate_webifier(&mut f, &args, &kwargs).await.is_err());
        delegation::lock(&mut f, delegate, victim_ship).await.unwrap();
        delegation::activate_webifier(&mut f, &args, &kwargs).await.unwrap();
        delegation::delegated_target(&f, drone, DroneOrder::Assist(delegate), victim_ship).await.unwrap();
        let guard = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if let Some(Some(guard)) = f.world.with(f.system, move |s| {
                    let record = s.drone(drone)?;
                    if record.order() != DroneOrder::Assist(delegate) { return None; }
                    let guard = crate::services::effects::space_source::SourceGuard::Drone { source: drone, target: victim_ship, generation: record.order_generation() };
                    guard.valid(s).then_some(guard)
                }).await { break guard; }
                assert!(f.world.after(f.system, 100).await);
            }
        }).await.unwrap();
        let mut attempt = weapon_admission::admitted(&f, guard, drone, drone_type).await.unwrap();
        let facts = attempt.facts();
        assert_eq!((facts.entity.item_id, facts.context.ship_id, facts.actual_actor_character), (drone, Some(f.ship), Some(f.owner)));
        assert!(facts.controller_assembly_id.is_some());
        let source = DamageSource { attacker_id: Some(f.owner), attacker_ball_id: Some(drone), source_ship_id: Some(drone), source_ship_type: Some(drone_type), facts: Some(facts), ..Default::default() };
        let snapshot = f.world.with(f.system, move |s| {
            assert!(guard.valid(s));
            s.apply_damage(victim_ship, [1e30; 4], source, false).unwrap().unwrap().first_lethal.unwrap()
        }).await.unwrap();
        attempt.disarm();
        let mut context = PlayerLossContext::new(None, [0.0; 3]);
        if matches!(case, ReconcileCase::NewAward) { context.drop_seed = 117; }
        let pending = Arc::new(context);
        *infinity_core::poison::lock_or_exit(pending.rights.lock()) = Some(snapshot.loot_rights);
        let (token, generation) = (snapshot.token, snapshot.generation);
        assert!(f.world.with(f.system, { let pending = pending.clone(); move |s| s.install_player_loss_context(victim_ship, token, generation, pending) }).await.unwrap());
        let input = LossInput { position: snapshot.position, source: snapshot.source.clone(), lethal_at: snapshot.lethal_at,
            contributions: snapshot.contributions.clone(), victim: snapshot.victim, context: snapshot.victim_context,
            conflict: snapshot.conflict, pending: pending.clone(), recloner: snapshot.recloner.clone() };
        let prepare = |input: &LossInput, positive| crate::services::ship::killmarks::prepare(input, &f.sde, positive).unwrap().candidate();
        assert_eq!(prepare(&input, true).unwrap().ship, f.ship);
        assert!(prepare(&input, false).is_none());
        let mut invalid = input.clone(); invalid.victim.character_id = None;
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.victim.type_id = i32::MAX; invalid.context.ship_type_id = Some(i32::MAX);
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.source.facts = None;
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.source.facts.as_mut().unwrap().actual_actor_character = None;
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.source.facts.as_mut().unwrap().context.ship_type_id = Some(i32::MAX);
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.victim.corporation_id = None; invalid.context.corporation_id = None;
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.source.force_origin = Some(infinity_service::facts::FactOrigin::Gm);
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.source.facts.as_mut().unwrap().controller_assembly_id = None;
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.source.facts.as_mut().unwrap().source_is_npc = true;
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.source.facts.as_mut().unwrap().context.origin = infinity_service::facts::FactOrigin::Qa;
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.source.facts.as_mut().unwrap().context.corporation_id = None;
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.victim.character_id = Some(f.owner);
        assert!(prepare(&invalid, true).is_none());
        let mut invalid = input.clone(); invalid.victim.corporation_id = Some(corps[0]); invalid.context.corporation_id = Some(corps[0]);
        assert!(prepare(&invalid, true).is_none());
        let excluded_type = f.sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP) && ty.group_id.is_some_and(|group| excluded.contains(&group))).unwrap().type_id;
        let mut invalid = input.clone(); invalid.victim.type_id = excluded_type; invalid.context.ship_type_id = Some(excluded_type);
        assert!(prepare(&invalid, true).is_none());
        pending.prepare_killmarks(&input, &f.sde, snapshot.pending_damage.is_some()).unwrap();
        let identity = infinity_service::identity::Identity { char_id: victim, ship_id: Some(victim_ship), corp_id: corps[1], station_id: None, system_id: Some(f.system) };
        let transaction = f.db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox<OnlineChanged>| {
            let input = input.clone(); let sde = f.sde.clone(); let snapshot = snapshot.clone();
            Box::pin(async move {
                let xid = infinity_storage::dao::transaction_attempt::current_in(tx).await.map_err(db_err)?;
                *infinity_core::poison::lock_or_exit(input.pending.attempt.lock()) = Some(xid);
                let prepared = prepare_player_loss(tx, &sde, &identity, &input, None, &Default::default(), outbox, None).await?.unwrap();
                let outcome = destroy_ship_in_transaction(tx, outbox, &identity, &sde, &input, prepared, None, &[], &[]).await?.0;
                if let Some(damage) = &snapshot.pending_damage { damage.append(outbox); }
                if matches!(case, ReconcileCase::Rollback) {
                    return Err(CallError::Internal(anyhow::anyhow!("forced loss rollback")));
                }
                Ok::<_, CallError>(outcome)
            })
        }, |outcome, _| async move { Ok(outcome) }).await;
        if matches!(case, ReconcileCase::Rollback) {
            assert!(transaction.is_err());
            assert!(pending.prepared.lock().unwrap().is_some());
            let before = pending.killmarks.lock().unwrap().clone();
            let crate::services::ship::killmarks::Plan::Ready { pin: old_pin, candidate } = &before else { panic!("expected admitted policy") };
            let identity = (old_pin.namespace().to_owned(), old_pin.version().to_owned(), *old_pin.fingerprint(), *candidate);
            crate::services::ship::appearance::gm::change(&f.db, &f.world, &f.sde, infinity_core::consts::GM_ROLES,
                crate::services::ship::appearance::gm::Target::Item(f.ship), crate::services::ship::appearance::gm::Change::Kills(7)).await.unwrap();
            assert!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.is_empty());
            reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.unwrap();
            assert!(pending.prepared.lock().unwrap().is_none());
            assert_eq!(f.world.with(f.system, move |s| s.combat_phase(victim_ship)).await.flatten(), Some(crate::space::combat::CombatPhase::Live));
            pending.prepare_killmarks(&input, &f.sde, true).unwrap();
            let after = pending.killmarks.lock().unwrap().clone();
            let crate::services::ship::killmarks::Plan::Ready { pin, candidate } = &after else { panic!("expected retained policy") };
            assert!(pin.same_package(old_pin));
            assert_eq!((pin.namespace().to_owned(), pin.version().to_owned(), *pin.fingerprint(), *candidate), identity);
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, f.ship).await.unwrap().unwrap().player_kills, 7);
            return;
        }
        transaction.unwrap().unwrap();
        let original: serde_json::Value = serde_json::from_str(&f.db.query_one("SELECT physical_loss::text AS physical_loss FROM game.killmails WHERE victim_item_id=$1", &[&victim_ship]).await.unwrap().get::<_, String>("physical_loss")).unwrap();
        let consumed = if let Some(loot) = loot {
            let debris = infinity_storage::dao::items::persistent_debris::by_source(&f.db, victim_ship).await.unwrap().unwrap();
            f.world.converge_loss_debris(victim_ship).await.unwrap();
            let root = debris.root;
            let ship = f.ship;
            let point = f.world.with(f.system, move |s| {
                let wreck = s.sampled_ball(root).unwrap();
                let radius = f64::from(wreck.radius).max(f64::from(s.ball(victim_ship).unwrap().radius));
                let offset = radius + f64::from(s.ball(ship).unwrap().radius) + crate::services::ship::transition_fixture::APPROACH_CLEARANCE;
                crate::services::ship::transition_fixture::approach_candidates(wreck.pos, offset)
                    .find(|&point| crate::services::ship::transition_fixture::pose_clear(s, &[ship], f64::from(s.ball(ship).unwrap().radius), point))
            }).await.flatten().unwrap();
            assert!(crate::services::ship::transition_fixture::place_stopped(&f.world, f.system, ship, point).await);
            let dropped = infinity_storage::dao::items::loading::load_items(&f.db, infinity_storage::dao::items::loading::ItemQuery::Id(loot)).await.unwrap().pop().unwrap();
            assert!(dropped.quantity > 1 && dropped.location_id == root);
            crate::services::crimewatch::control::set_safety(&f.db, &f.world, f.owner,
                crate::services::crimewatch::control::SafetyLevel::Partial).await.unwrap();
            let taker = infinity_service::identity::Identity { char_id: f.owner, ship_id: Some(ship), corp_id: corps[0], station_id: None, system_id: Some(f.system) };
            let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
            let taken = crate::services::inventory::movement::move_item(&taker, &f.db, &f.world, &f.sde,
                Some(f.system), sender, &crate::services::inventory::access::Container::Item(ship),
                loot, Some(root), Some(infinity_core::consts::FLAG_CARGO), Some(1)).await.unwrap().unwrap();
            let item = infinity_storage::dao::items::loading::load_items(&f.db, infinity_storage::dao::items::loading::ItemQuery::Id(taken)).await.unwrap().pop().unwrap();
            assert_eq!((item.owner_id, item.location_id, item.quantity), (f.owner, ship, 1));
            Some((root, loot, taken, dropped.quantity - 1))
        } else { None };
        let mut conflicting = original.clone();
        conflicting["source"]["owner"] = serde_json::json!(victim + 1);
        f.db.execute("UPDATE game.killmails SET physical_loss=$2::text::jsonb WHERE victim_item_id=$1", &[&victim_ship, &conflicting.to_string()]).await.unwrap();
        assert!(reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.is_err());
        assert_eq!(f.world.with(f.system, move |s| s.combat_phase(victim_ship)).await.flatten(), Some(crate::space::combat::CombatPhase::Dying { token }));
        f.db.execute("UPDATE game.killmails SET physical_loss=$2::text::jsonb WHERE victim_item_id=$1", &[&victim_ship, &original.to_string()]).await.unwrap();
        let receipt = pending.prepared.lock().unwrap().clone().unwrap();
        *pending.prepared.lock().unwrap() = None;
        assert!(reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.is_err());
        *pending.prepared.lock().unwrap() = Some(receipt.clone());
        pending.prepared.lock().unwrap().as_mut().unwrap().killmark.award = crate::services::ship::killmarks::Award::Applied { before: 0, after: 2 };
        assert!(reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.is_err());
        assert_eq!(f.world.with(f.system, move |s| s.combat_phase(victim_ship)).await.flatten(), Some(crate::space::combat::CombatPhase::Dying { token }));
        *pending.prepared.lock().unwrap() = Some(receipt);
        let group = infinity_storage::dao::repairable_ship::list_owned(&f.db, victim).await.unwrap().into_iter()
            .find(|selection| selection.group.shape.item.get() == victim_ship).unwrap().group;
        let victim_life = group.shape.assembly.unwrap().get();
        f.db.execute("UPDATE game.repairable_recovery_groups SET source_ship_assembly_id=nextval('game.ship_assembly_id_seq') WHERE group_id=$1", &[&group.id.get()]).await.unwrap();
        assert!(reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.is_err());
        assert_eq!(f.world.with(f.system, move |s| s.combat_phase(victim_ship)).await.flatten(), Some(crate::space::combat::CombatPhase::Dying { token }));
        f.db.execute("UPDATE game.repairable_recovery_groups SET source_ship_assembly_id=$2 WHERE group_id=$1", &[&group.id.get(), &victim_life]).await.unwrap();
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, f.ship).await.unwrap().unwrap().player_kills, 1);
        if matches!(case, ReconcileCase::Repack) {
            let owner = f.owner; let ship = f.ship;
            let station = f.sde.map.stations().find(|station| station.solar_system_id == Some(f.system)
                && f.sde.map.celestial(station.station_id).is_some_and(|c| c.x.is_some() && c.y.is_some() && c.z.is_some())).unwrap().station_id;
            f.client.session.apply(vec![("userid", marshal::Value::Int(f.account)), ("charid", marshal::Value::Int(owner)),
                ("shipid", marshal::Value::Int(ship)), ("corpid", marshal::Value::Int(corps[0])), ("solarsystemid2", marshal::Value::Int(f.system))]);
            f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
            let identity = infinity_service::identity::Identity { char_id: owner, ship_id: Some(ship), corp_id: corps[0], station_id: None, system_id: Some(f.system) };
            crate::services::ship::transition_fixture::dock_at_station(&mut f.client, &identity, f.system, station, ship).await;
            f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
            let replacement = crate::services::fitting::ship::gm_create_ship(&mut f.client, owner, infinity_core::consts::TYPE_CAPSULE).await.unwrap();
            crate::space::session_change::test_support::wait_for_ship_change().await;
            crate::services::ship::transition_fixture::board_call(&mut f.client, replacement, marshal::Value::Int(ship)).await.unwrap();
            repackage(&mut f.client, ship, station).await.unwrap();
            assert!(f.db.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&ship]).await.unwrap().is_none());
            reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.unwrap();
            assert!(f.db.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&ship]).await.unwrap().is_none());
            assert_eq!(infinity_storage::dao::characters::selection::ship_id(&f.db, owner).await.unwrap(), Some(replacement));
            assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
            return;
        }
        if matches!(case, ReconcileCase::Recovery) {
            let owner = f.owner; let ship = f.ship;
            f.client.session.apply(vec![("userid", marshal::Value::Int(f.account)), ("charid", marshal::Value::Int(owner)),
                ("shipid", marshal::Value::Int(ship)), ("corpid", marshal::Value::Int(corps[0])), ("solarsystemid2", marshal::Value::Int(f.system))]);
            f.world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
            let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
            f.client.notify_tx = sender.clone();
            f.world.register_pilot(owner, sender);
            let facts = f.world.with(f.system, move |s| s.prepare_combat_source(delegate_ship, None, None, None,
                infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
                move |s| s.pilot_ball(delegate).is_some_and(|ball| ball.id == delegate_ship))).await.unwrap().unwrap();
            let outcome = apply_damage_guarded(&f.db, &f.world, f.system, ship, [1e30; 4], DamageSource {
                attacker_id: Some(delegate), attacker_ball_id: Some(delegate_ship), source_ship_id: Some(delegate_ship),
                source_ship_type: Some(hull), facts: Some(facts), ..Default::default()
            }, false, |_| true).await.unwrap().unwrap();
            assert!(outcome.lethal);
            let destroyed = std::iter::from_fn(|| notices.try_recv().ok())
                .find_map(|(event, args)| (event == "__ship_destroyed" && args.first().and_then(marshal::Value::as_int) == Some(ship)).then_some(args))
                .expect("committed source loss notification");
            let capsule = destroyed[4].as_int().unwrap();
            assert_ne!(capsule, ship);
            crate::services::ship_destroyed(&mut f.client, &destroyed).await.unwrap();
            assert_eq!(f.client.session.int("shipid"), Some(capsule));
            assert_eq!(infinity_storage::dao::characters::selection::ship_id(&f.db, owner).await.unwrap(), Some(capsule));
            assert_eq!(f.world.online_session(owner).unwrap().ship_id, Some(capsule));
            assert_eq!(f.world.with(f.system, move |s| s.pilot_ball(owner).map(|ball| ball.id)).await.flatten(), Some(capsule));
            let group = infinity_storage::dao::repairable_ship::list_owned(&f.db, owner).await.unwrap().into_iter()
                .find(|selection| selection.group.shape.item.get() == ship).unwrap();
            let member = group.items.iter().find(|member| member.item.get() == ship).unwrap();
            let restored = purchase_and_withdraw(&mut f, owner, group.group.id, member.id).await;
            assert_ne!(restored, ship);
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, restored).await.unwrap().unwrap().player_kills, 1);
            reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.unwrap();
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, restored).await.unwrap().unwrap().player_kills, 1);
            assert!(f.db.query_opt("SELECT 1 FROM game.items WHERE item_id=$1", &[&ship]).await.unwrap().is_none());
            assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
            return;
        }
        if matches!(case, ReconcileCase::Stale) {
            let login = crate::handshake::Login { user_id: f.account, user_name: "fixture".into(), role: 0, client_id: victim, session_id: victim, language_id: "EN".into() };
            let (_listener, _peer, mut client) = crate::services::tests::connected_client(f.db.clone(), f.sde.clone(), f.world.clone(), Arc::new(infinity_config::Config::default()), login).await;
            client.session.apply(vec![("userid", marshal::Value::Int(f.account)), ("charid", marshal::Value::Int(victim)),
                ("shipid", marshal::Value::Int(victim_ship)), ("corpid", marshal::Value::Int(corps[1])), ("solarsystemid2", marshal::Value::Int(f.system))]);
            f.world.set_online_session(victim, infinity_core::session::OnlineSession::from_session(&client.session));
            let ship = f.ship;
            assert_eq!(f.world.with(f.system, move |s| s.ball(ship).and_then(|ball| ball.slim.iter().find(|(key, _)| *key == "kills").and_then(|(_, value)| value.as_int()))).await.flatten(), Some(0));
            reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.unwrap();
            assert_eq!(f.world.with(f.system, move |s| s.ball(ship).and_then(|ball| ball.slim.iter().find(|(key, _)| *key == "kills").and_then(|(_, value)| value.as_int()))).await.flatten(), Some(1));
            assert!(f.world.ball(f.system, victim_ship).await.is_none());
            return;
        }
        if matches!(case, ReconcileCase::NewAward) {
            let (new_victim, new_ship) = f.add_pilot().await;
            loss_sources.push(new_ship);
            f.db.transaction(|tx, _: &mut ()| Box::pin(async move {
                infinity_storage::dao::items::ship_assembly::begin_new(tx, &[new_ship]).await
            }), |(), ()| async move { Ok(()) }).await.unwrap();
            f.db.execute("UPDATE game.characters SET corporation_id=$2 WHERE character_id=$1", &[&new_victim, &corps[1]]).await.unwrap();
            let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: new_ship, type_id: hull, owner_id: new_victim, corporation_id: corps[1], alliance_id: -1, pos: [0.0; 3] };
            let prepared = crate::services::ship::balls::piloted(&f.db, f.sde.clone(), &row, new_victim, 0.0).await.unwrap();
            f.world.with(f.system, move |s| { s.take(new_ship); prepared.install(s, |s, ball| s.add_ship(ball)); }).await.unwrap();
            let ship = f.ship; let owner = f.owner;
            let facts = f.world.with(f.system, move |s| s.prepare_combat_source(ship, None, None, None,
                infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
                move |s| s.pilot_ball(owner).is_some_and(|ball| ball.id == ship))).await.unwrap().unwrap();
            let outcome = apply_damage_guarded(&f.db, &f.world, f.system, new_ship, [1e30; 4], DamageSource {
                attacker_id: Some(owner), attacker_ball_id: Some(ship), source_ship_id: Some(ship),
                source_ship_type: Some(hull), facts: Some(facts), ..Default::default()
            }, false, |_| true).await.unwrap().unwrap();
            assert!(outcome.lethal);
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, ship).await.unwrap().unwrap().player_kills, 2);
            let other_group = infinity_storage::dao::repairable_ship::list_owned(&f.db, new_victim).await.unwrap().into_iter()
                .find(|selection| selection.group.shape.item.get() == new_ship).unwrap().group.id;
            let members: Vec<i64> = f.db.query("UPDATE game.repairable_recovery_items SET group_id=$2 WHERE group_id=$1 RETURNING member_id",
                &[&group.id.get(), &other_group.get()]).await.unwrap().iter().map(|row| row.get("member_id")).collect();
            assert!(!members.is_empty());
            assert!(reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.is_err());
            assert_eq!(f.world.with(f.system, move |s| s.combat_phase(victim_ship)).await.flatten(), Some(crate::space::combat::CombatPhase::Dying { token }));
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, ship).await.unwrap().unwrap().player_kills, 2);
            f.db.execute("UPDATE game.repairable_recovery_items SET group_id=$2 WHERE member_id=ANY($1)", &[&members, &group.id.get()]).await.unwrap();
            let (root, loot, taken, remaining) = consumed.unwrap();
            let reports = f.db.query_one("SELECT count(*) AS n FROM game.killmails WHERE victim_item_id=ANY($1)", &[&[victim_ship, new_ship].as_slice()]).await.unwrap().get::<_, i64>("n");
            let mail = f.db.query("SELECT message_id FROM game.mail_status WHERE char_id=ANY($1) ORDER BY message_id", &[&[victim, new_victim, owner].as_slice()]).await.unwrap().iter().map(|row| row.get::<_, i64>("message_id")).collect::<Vec<_>>();
            let balances = [infinity_storage::dao::wallets::characters::balance(&f.db, victim).await.unwrap(),
                infinity_storage::dao::wallets::characters::balance(&f.db, new_victim).await.unwrap(),
                infinity_storage::dao::wallets::characters::balance(&f.db, owner).await.unwrap()];
            let inventory_sql = "SELECT COALESCE(jsonb_agg(to_jsonb(i) ORDER BY item_id), '[]'::jsonb)::text AS items FROM game.items i WHERE location_id=$1 OR item_id=$2";
            let items: serde_json::Value = serde_json::from_str(&f.db.query_one(inventory_sql, &[&root, &taken]).await.unwrap().get::<_, String>("items")).unwrap();
            let credits = crate::db::outbox::tests::events(&f.db, "PlayerKillCredited", owner).await.len();
            reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.unwrap();
            assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, ship).await.unwrap().unwrap().player_kills, 2);
            assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
            assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", new_victim).await.len(), 1);
            assert_eq!(f.db.query_one("SELECT count(*) AS n FROM game.killmails WHERE victim_item_id=ANY($1)", &[&[victim_ship, new_ship].as_slice()]).await.unwrap().get::<_, i64>("n"), reports);
            assert_eq!(serde_json::from_str::<serde_json::Value>(&f.db.query_one("SELECT physical_loss::text AS physical_loss FROM game.killmails WHERE victim_item_id=$1", &[&victim_ship]).await.unwrap().get::<_, String>("physical_loss")).unwrap(), original);
            assert_eq!(f.db.query("SELECT message_id FROM game.mail_status WHERE char_id=ANY($1) ORDER BY message_id", &[&[victim, new_victim, owner].as_slice()]).await.unwrap().iter().map(|row| row.get::<_, i64>("message_id")).collect::<Vec<_>>(), mail);
            assert_eq!([infinity_storage::dao::wallets::characters::balance(&f.db, victim).await.unwrap(),
                infinity_storage::dao::wallets::characters::balance(&f.db, new_victim).await.unwrap(),
                infinity_storage::dao::wallets::characters::balance(&f.db, owner).await.unwrap()], balances);
            assert_eq!(serde_json::from_str::<serde_json::Value>(&f.db.query_one(inventory_sql, &[&root, &taken]).await.unwrap().get::<_, String>("items")).unwrap(), items);
            let remainder = infinity_storage::dao::items::loading::load_items(&f.db, infinity_storage::dao::items::loading::ItemQuery::Id(loot)).await.unwrap().pop().unwrap();
            assert_eq!((remainder.location_id, remainder.quantity), (root, remaining));
            assert_eq!(infinity_storage::dao::items::persistent_debris::by_source(&f.db, victim_ship).await.unwrap().unwrap().root, root);
            assert_eq!(f.db.query_one("SELECT count(*) AS n FROM game.persistent_debris WHERE source_ship_id=$1", &[&victim_ship]).await.unwrap().get::<_, i64>("n"), 1);
            assert_eq!(crate::db::outbox::tests::events(&f.db, "PlayerKillCredited", owner).await.len(), credits);
            return;
        }
        crate::services::ship::appearance::gm::change(&f.db, &f.world, &f.sde, infinity_core::consts::GM_ROLES,
            crate::services::ship::appearance::gm::Target::Item(f.ship), crate::services::ship::appearance::gm::Change::Kills(1001)).await.unwrap();
        let (destiny, mut events) = tokio::sync::mpsc::unbounded_channel();
        f.world.observe(f.system, f.owner, f.ship, destiny).await.unwrap();
        while events.try_recv().is_ok() {}
        reconcile_locked(&f.db, &f.world, f.system, &snapshot).await.unwrap();
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, f.ship).await.unwrap().unwrap().player_kills, 1001);
        let ship = f.ship;
        assert_eq!(f.world.with(f.system, move |s| s.ball(ship).and_then(|ball| ball.slim.iter().find(|(key, _)| *key == "kills").and_then(|(_, value)| value.as_int()))).await.flatten(), Some(1001));
        assert!(std::iter::from_fn(|| events.try_recv().ok()).all(|delivery| match delivery {
            crate::space::SceneDelivery::Destiny(batch) => batch.events().iter().all(|event| !event.items().and_then(|p| p.get(1)).and_then(marshal::Value::items)
                .is_some_and(|call| call.first().and_then(marshal::Value::as_text).is_some_and(|name| name == "OnSlimItemChange"))),
            crate::space::SceneDelivery::Notify { .. } => true,
        }));
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, delegate_ship).await.unwrap().unwrap().player_kills, 0);
        assert!(f.db.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&drone]).await.unwrap().is_none());
        assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", victim).await.len(), 1);
        let _ = fleet;
    }).await;
    for ship in loss_sources {
        crate::services::tests::fixture::cleanup_loss_debris(&f.db, ship, Some((&f.world, f.system))).await.unwrap();
    }
    let _ = std::fs::remove_dir_all(root);
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
