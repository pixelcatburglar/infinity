//! Full consumers of the deployed, converted package. Run each exact scenario
//! in its own process with tests-content,tests-ships,tests-combat and the real mod.
#![cfg(all(feature = "tests-ships", feature = "tests-combat"))]
use super::*;
use crate::services::drones::tests::fixture::Fixture;
use crate::lua::content::exploration_dungeons as model;
use infinity_service::call::Call;
use infinity_core::consts::{FLAG_CARGO, GROUP_SOLAR_SYSTEM, dogma::{ATTR_REQUIRED_SKILLS, ATTR_REQUIRED_SKILL_LEVELS}};
use std::{path::PathBuf, time::Duration};
use crate::space::SceneDelivery;

pub(in crate::services::exploration) async fn site_completions(db: &Db, site: i64) -> Vec<crate::lua::events::GameEvent> {
    db.query("SELECT schema_version, payload::text AS payload FROM game.progress_events
        WHERE kind='ExplorationSiteCompleted' ORDER BY recorded_at, ordinal", &[]).await.unwrap().iter().filter_map(|row| {
            let event = crate::progress::codec::decode(row.get("schema_version"), "ExplorationSiteCompleted", &row.get::<_, String>("payload")).unwrap();
            matches!(&event, crate::lua::events::GameEvent::ExplorationSiteCompleted { site_id, .. } if *site_id == site).then_some(event)
        }).collect()
}

fn set_state_bag(rx: &mut tokio::sync::mpsc::UnboundedReceiver<SceneDelivery>) -> Value {
    while let Ok(SceneDelivery::Destiny(events)) = rx.try_recv() {
        for event in &events.events() {
            let Value::Tuple(outer) = event else { continue };
            let Some(Value::Tuple(inner)) = outer.get(1) else { continue };
            if inner.first() != Some(&Value::str("SetState")) { continue; }
            if let Some(Value::Tuple(args)) = inner.get(1) {
                if let Some(bag) = args.first() { return bag.clone(); }
            }
        }
    }
    panic!("initial SetState not delivered");
}

pub(in crate::services::exploration) async fn install_pilot(f: &Fixture, pos: V3) {
    let row = f.db.query_one("SELECT type_id FROM game.items WHERE item_id=$1", &[&f.ship]).await.unwrap();
    let ship_type: i32 = row.get("type_id");
    let returning = infinity_storage::dao::items::space_ships::FreeShip {
        item_id: f.ship, type_id: ship_type, owner_id: f.owner, corporation_id: 1, alliance_id: -1, pos,
    };
    let prepared = crate::services::ship::balls::piloted(&f.db, f.sde.clone(), &returning, f.owner, 0.0).await.ok().unwrap();
    f.world.with(f.system, move |actor| prepared.install(actor, |actor, ball| actor.add_ship(ball))).await.unwrap();
    crate::services::tests::fixture::bind_cold(&f.world, f.system, ship_type, &[(f.owner, f.ship)]).await;
}

pub(in crate::services::exploration) async fn fixture() -> (Fixture, PathBuf) {
    crate::tests::init_config();
    let _ = tracing_subscriber::fmt().with_env_filter("infinity_server=info,infinity_server::space::unload=debug").with_test_writer().try_init();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let world = World::new(db.clone(), sde.clone(), 1);
    let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    assert!(config.lua.enabled, "the production content host must be enabled");
    let index = config.lua.mod_dirs.iter().position(|root|
        std::path::Path::new(root).join("exploration_dungeons.lua").is_file()).expect("deployed converted exploration mod");
    let source = PathBuf::from(&config.lua.mod_dirs[index]);
    let root = std::env::temp_dir().join(format!("exploration-content-consumer-{}", crate::handshake::random_u64()));
    std::fs::create_dir_all(root.join("content/exploration_dungeons/data")).unwrap();
    for name in ["exploration_dungeons.lua", "content/exploration_dungeons/policy.lua", "content/exploration_dungeons/data/policy.json"] {
        std::fs::copy(source.join(name), root.join(name)).unwrap();
    }
    config.lua.mod_dirs[index] = root.to_string_lossy().into_owned();
    crate::services::tests::fixture::start_content_host(&config, &db, &sde, &world).await;
    let fixture = Fixture::low_security_system().await;
    let stationary = fixture.world.remove_ball(fixture.system, fixture.ship).await.unwrap();
    install_pilot(&fixture, stationary.pos).await;
    ensure_loaded(&fixture.db, &fixture.world, fixture.system).await.unwrap();
    (fixture, root)
}

fn stable_npc(sde: &Sde, id: i32) -> bool {
    use infinity_core::consts::dogma::{ATTR_ENTITY_SHIELD_BOOST_AMOUNT, ATTR_ENTITY_ARMOR_REPAIR_AMOUNT,
        EFFECT_NPC_BEHAVIOR_SHIELD_BOOST, EFFECT_NPC_BEHAVIOR_ARMOR_REPAIR};
    let ty = sde.types.get(id).unwrap();
    ty.attribute(ATTR_ENTITY_SHIELD_BOOST_AMOUNT).unwrap_or(0.0) <= 0.0
        && ty.attribute(ATTR_ENTITY_ARMOR_REPAIR_AMOUNT).unwrap_or(0.0) <= 0.0
        && ty.effects().iter().all(|effect| !matches!(effect.effect_id,
            EFFECT_NPC_BEHAVIOR_SHIELD_BOOST | EFFECT_NPC_BEHAVIOR_ARMOR_REPAIR))
        && ty.group_id.and_then(|group| sde.wrecks.get(id, group, ty.race_id.unwrap_or(0))).is_none()
}

async fn generated(f: &Fixture) -> Site {
    let info = system_info(&f.sde, f.system).unwrap();
    let hull = f.world.ball(f.system, f.ship).await.unwrap().type_id;
    let mut taken = system_sites(f.system).into_iter().map(|site| site.target).collect();
    let id = infinity_storage::dao::exploration::next_site_id(&f.db).await.unwrap();
    let site = (0..512).find_map(|_| {
        let site = combat_site(id, &f.sde, f.system, &info, Kind::Signature, &mut taken).unwrap()?;
        let definition = dungeons::definition(&site).unwrap();
        let entry = definition.room(definition.entry).unwrap();
        let first = entry.gates.iter().find(|gate| gate.allowed_types.is_empty() || gate.allowed_types.contains(&hull))
            .and_then(|gate| definition.room(gate.destination))?;
        let stable = definition.waves.iter().filter(|wave| wave.room == first.id && wave.trigger == model::Trigger::Room)
            .flat_map(|wave| &wave.spawns).filter(|spawn| spawn.candidates.iter().all(|choice| stable_npc(&f.sde, choice.type_id))).count();
        (definition.rooms.len() == 3 && entry.restricted && stable >= 2
            && definition.waves.iter().any(|wave| wave.room != first.id)
            && first.gates.iter().any(|gate| gate.allowed_types.is_empty() || gate.allowed_types.contains(&hull))).then_some(site)
    }).expect("real generated entry pocket and two combat rooms with stable sentry survivors");
    save_site(&f.db, &site).await.unwrap();
    state().sites.insert(site.id, site.clone());
    dungeons::install_regions(&f.world, &site).await.unwrap();
    site
}

pub(in crate::services::exploration) async fn park(f: &Fixture, position: V3) {
    let ship = f.ship;
    f.world.with(f.system, move |actor| actor.command(ship, move |ball, _, _| {
        ball.mode = crate::space::MODE_STOP;
        ball.speed_fraction = 0.0;
        ball.segment_acceleration = None;
        ball.pos = position;
        ball.vel = [0.0; 3];
        ball.old_pos = position;
        ball.old_vel = [0.0; 3];
        Vec::new()
    })).await.unwrap();
    assert!(f.world.after(f.system, 1_000).await);
}

pub(in crate::services::exploration) async fn warp(f: &mut Fixture, site: &Site) -> tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery> {
    let role = f.client.login.role;
    f.client.login.role |= infinity_core::consts::ROLE_QA;
    let args = [Value::tuple([Value::str(&site.target)])];
    super::super::dispatch(&mut f.client, &Call { request: None,
        service: "scanMgr", method: "QAScanSites", args: &args, kwargs: &Value::Dict(Vec::new()), bound: false, bind_params: None,
    }).await.unwrap().unwrap();
    f.client.login.role = role;
    let origin = [site.pos[0] + 1_000_000.0, site.pos[1], site.pos[2]];
    park(f, origin).await;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    f.world.observe(f.system, f.owner, f.ship, tx).await.unwrap();
    super::super::warp_to_scan(&mut f.client, &site.target, 0.0, None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            if state().sites.get(&site.id).is_some_and(|current| current.run.active_rooms.contains(&dungeons::definition(site).unwrap().entry)
                && !current.run.loading) { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("real warp exit must admit the dungeon");
    assert!(f.world.after(f.system, 1_000).await);
    rx
}

async fn kill(f: &Fixture, id: i64) {
    use crate::services::combat::damage::{apply_damage_guarded, DamageSource};
    use infinity_service::facts::FactOrigin;
    assert!(apply_damage_guarded(&f.db, &f.world, f.system, id, [0.0; 4],
        DamageSource { force_origin: Some(FactOrigin::Gm), ..Default::default() }, true, |_| true)
        .await.unwrap().expect("real lethal settlement").lethal);
}

async fn clear_room(f: &Fixture, site: &Site, room: i64) {
    park(f, [site.pos[0] + 1_000_000.0, site.pos[1], site.pos[2]]).await;
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            let snapshot = state().sites.get(&site.id).cloned().unwrap();
            let definition = dungeons::definition(&snapshot).unwrap();
            if definition.waves.iter().filter(|wave| wave.room == room).all(|wave| snapshot.run.cleared.contains(&wave.key)) { break; }
            let roster = snapshot.npcs.unwrap_or_default();
            let live = f.world.with(f.system, move |actor| roster.into_iter().filter(|id| actor.is_npc(*id)).collect::<Vec<_>>()).await.unwrap();
            for id in live { kill(f, id).await; }
            assert!(f.world.after(f.system, 1_000).await);
        }
    }).await.expect("all real room waves must clear");
}

async fn gate(f: &mut Fixture, site: &Site, room: i64) -> i64 {
    let snapshot = state().sites[&site.id].clone();
    let definition = dungeons::definition(&snapshot).unwrap();
    let entry = definition.room(room).unwrap();
    let (id, _, index) = snapshot.run.gates.iter().find(|(_, current, _)| *current == room).copied().unwrap();
    let destination = entry.gates[index].destination;
    let ball = f.world.ball(f.system, id).await.unwrap();
    park(f, [ball.pos[0] + f64::from(ball.radius) + 100.0, ball.pos[1], ball.pos[2]]).await;
    let args = [Value::Int(id)];
    let call = Call { request: None, service: "keeper", method: "ActivateAccelerationGate", args: &args, kwargs: &Value::None, bound: false, bind_params: None };
    super::super::dispatch(&mut f.client, &call).await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            if state().sites.get(&site.id).is_some_and(|current| current.run.active_rooms.contains(&destination) && !current.run.loading) { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("native gate warp exit");
    destination
}

pub(in crate::services::exploration) async fn cleanup(f: &Fixture, system: i64, baseline: &HashSet<i64>) {
    f.world.system(system).await.unwrap();
    let _settlement = infinity_economy::market::lock().await;
    for row in infinity_storage::dao::exploration::sites(&f.db, system).await.unwrap().into_iter().filter(|row| !baseline.contains(&row.id)) {
        let site = state().sites.remove(&row.id);
        let rocks = infinity_storage::dao::asteroids::delete_field(&f.db, system, row.id).await.unwrap();
        if let Some(site) = site {
            for id in site.npcs.iter().flatten().chain(site.containers.iter().flatten()) { f.world.remove_ball(system, *id).await; }
            for ball in site.run.scenery.iter() { f.world.remove_ball(system, ball.id).await; }
        }
        for id in row.containers.iter().flatten() { infinity_storage::dao::exploration::delete_container(&f.db, *id).await.unwrap(); }
        let id = row.id;
        f.world.with(system, move |actor| {
            actor.remove_asteroid_field(id, &rocks);
            actor.remove_dungeon_regions(id);
        }).await.unwrap();
        delete_site(&f.db, row.id).await.unwrap();
    }
    assert!(f.world.after(system, 1_000).await);
}

#[tokio::test]
#[ignore = "real converted mod, dedicated SDE database; run this exact test in its own process"]
async fn generated_warp_gate_and_native_59630_drop_use_final_room_point() {
    let (mut f, root) = fixture().await;
    let baseline = system_sites(f.system).into_iter().map(|site| site.id).collect();
    let result = crate::tests::catch_scenario(async {
        let site = generated(&f).await;
        let definition = dungeons::definition(&site).unwrap();
        let _scene = warp(&mut f, &site).await;
        clear_room(&f, &site, definition.entry).await;
        let ty = f.sde.types.get(59630).unwrap();
        for (&attribute, level) in ATTR_REQUIRED_SKILLS.iter().zip(ATTR_REQUIRED_SKILL_LEVELS) {
            if let (Some(skill), Some(level)) = (ty.attribute(attribute), ty.attribute(level)) {
                f.db.execute("INSERT INTO game.skills (character_id,type_id,level,skill_points) VALUES ($1,$2,$3,0) ON CONFLICT (character_id,type_id) DO UPDATE SET level=GREATEST(game.skills.level,EXCLUDED.level)",
                    &[&f.owner, &(skill as i32), &(level as i32)]).await.unwrap();
            }
        }
        let source: i64 = f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES (59630,$1,$2,$3,1,false) RETURNING item_id",
            &[&f.owner, &f.ship, &FLAG_CARGO]).await.unwrap().get("item_id");
        let create = Call { request: None, service: "fleetObjectHandler", method: "CreateFleet", args: &[], kwargs: &Value::None, bound: false, bind_params: None };
        crate::services::fleets::dispatch(&mut f.client, &create).await.unwrap().unwrap();
        let fleet = f.client.bound.values().find_map(|(service, value)| (service == "fleetObjectHandler").then(|| value.as_int()).flatten()).unwrap();
        let bound = Value::Int(fleet);
        crate::services::fleets::dispatch(&mut f.client, &Call { method: "Init", bound: true, bind_params: Some(&bound), ..create }).await.unwrap().unwrap();
        let room = definition.room(definition.entry).unwrap();
        let range = f.sde.space_components.cyno(59630).unwrap().deploy_range_m;
        let origin = site.pos;
        let bounds = room.bounds;
        let ship = f.ship;
        // The shared fixture enables collisions; do not park inside the gate
        // or scenery at the room centre and let physics displace the endpoint.
        let point = f.world.with(f.system, move |actor| {
            let clearance = f64::from(actor.ball(ship).unwrap().radius) + range + 1.0;
            [0.1, 0.5, 0.9].into_iter().flat_map(|x|
                [0.1, 0.5, 0.9].into_iter().flat_map(move |y|
                    [0.1, 0.5, 0.9].into_iter().map(move |z| [x, y, z])))
                .map(|fraction| std::array::from_fn(|axis|
                    origin[axis] + bounds[0][axis] + fraction[axis] * (bounds[1][axis] - bounds[0][axis])))
                .find(|point| actor.balls().filter(|ball| ball.id != ship).all(|ball|
                    dist(*point, actor.sample_position(ball.id).unwrap()) > clearance + f64::from(ball.radius)))
                .expect("room has a collision-free deployment point")
        }).await.unwrap();
        park(&f, point).await;
        let heading = f.world.with(f.system, { let ship = f.ship; move |actor| actor.heading(ship).unwrap() }).await.unwrap();
        // The ship itself is offset; the computed final deployment point is
        // inside the room. This exercises the endpoint, not a ship-centre predicate.
        park(&f, std::array::from_fn(|axis| point[axis] - heading[axis] * range)).await;
        let final_point = f.world.with(f.system, { let ship = f.ship; move |actor|
            actor.component_drop_position(ship, 0.0, range, &[], &[]).unwrap() }).await.unwrap();
        assert!(dist(final_point, point) < 0.01, "shared placement must land at the tested room point: {final_point:?} != {point:?}");
        assert!(f.world.with(f.system, move |actor| actor.dungeon_restricts_deployment(point)).await.unwrap());
        let params = Value::tuple([Value::Int(f.system), Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
        let args = [Value::list([Value::tuple([Value::Int(source), Value::Int(1)])]), Value::None, Value::Int(0)];
        let answer = crate::services::ship::dispatch(&mut f.client, &Call { request: None, service: "ship", method: "Drop", args: &args, kwargs: &Value::None, bound: true, bind_params: Some(&params) }).await.unwrap();
        assert!(answer.is_err() || answer.is_ok_and(|value| matches!(value, Value::Dict(rows) if rows.iter().all(|(_, value)|
            !matches!(value, Value::List(ids) if ids.iter().any(|id| id.as_int().is_some()))))));
        assert_eq!(f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&source]).await.unwrap().get::<_, i64>("location_id"), f.ship);
        crate::services::tests::fixture::park_clear_for_depot(&f.world, &f.sde, f.system, f.ship).await;
        let launched = crate::services::tests::fixture::native_drop_item(&mut f.client, f.system, source).await;
        assert_eq!(f.world.ball(f.system, launched).await.unwrap().type_id, 59630);
        kill(&f, launched).await;
        let destination = gate(&mut f, &site, definition.entry).await;
        assert_ne!(destination, definition.entry);
        assert!(state().sites[&site.id].run.active_rooms.contains(&destination));
        assert_eq!(state().sites[&site.id].content_version, site.content_version);
    }).await;
    cleanup(&f, f.system, &baseline).await;
    f.cleanup().await;
    std::fs::remove_dir_all(root).unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "real converted mod, dedicated SDE database; run this exact test in its own process"]
async fn real_room_wave_clearance_replaces_site_and_retires_only_its_regions() {
    let (mut f, root) = fixture().await;
    let baseline: HashSet<_> = system_sites(f.system).into_iter().map(|site| site.id).collect();
    let result = crate::tests::catch_scenario(async {
        let site = generated(&f).await;
        let definition = dungeons::definition(&site).unwrap();
        let _scene = warp(&mut f, &site).await;
        let mut room = definition.entry;
        loop {
            clear_room(&f, &site, room).await;
            if definition.waves.iter().all(|wave| state().sites[&site.id].run.cleared.contains(&wave.key)) { break; }
            room = gate(&mut f, &site, room).await;
        }
        let lingering = state().sites[&site.id].npcs.clone();
        arrive(&f.db, &f.world, f.account, f.system, site.id).await.unwrap();
        assert_eq!(state().sites[&site.id].npcs, lingering, "completed waves do not respawn during the real linger");
        assert!(site_completions(&f.db, site.id).await.is_empty(),
            "GM geometry cleanup is not a successful player combat site");
        let entered = crate::db::outbox::tests::events(&f.db, "ExplorationSiteEntered", f.owner).await;
        assert_eq!(entered.iter().filter(|event| matches!(event,
            crate::lua::events::GameEvent::ExplorationSiteEntered { site_id, .. } if *site_id == site.id)).count(), 1,
            "internal room gates are not additional site entries");
        tokio::time::timeout(Duration::from_secs(120), async {
            while state().sites.contains_key(&site.id) { tokio::time::sleep(Duration::from_millis(50)).await; }
        }).await.expect("actual encounter completion replacement");
        assert!(f.world.after(f.system, 1_000).await);
        assert!(!infinity_storage::dao::exploration::sites(&f.db, f.system).await.unwrap().iter().any(|row| row.id == site.id));
        let current = system_sites(f.system);
        assert!(current.iter().any(|replacement| !baseline.contains(&replacement.id)));
        for room in &definition.rooms {
            for corner in room.bounds {
                let point = std::array::from_fn(|axis| site.pos[axis] + corner[axis]);
                let expected = current.iter().filter(|site| site.dungeon_id.is_some()).any(|site| {
                    dungeons::definition(site).unwrap().rooms.iter().filter(|room| room.restricted).any(|room|
                        (0..3).all(|axis| point[axis] >= site.pos[axis] + room.bounds[0][axis] && point[axis] <= site.pos[axis] + room.bounds[1][axis]))
                });
                assert_eq!(f.world.with(f.system, move |actor| actor.dungeon_restricts_deployment(point)).await.unwrap(), expected);
            }
        }
    }).await;
    cleanup(&f, f.system, &baseline).await;
    f.cleanup().await;
    std::fs::remove_dir_all(root).unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "real converted mod, dedicated SDE database and INFINITY_TEST_ENABLE_IDLE_STOP; run this exact test in its own process"]
async fn retained_version_cold_actor_keeps_regions_claims_coordinates_and_npc_survivors() {
    assert!(crate::tests::init_config().gm.performance_testing);
    let (mut f, root) = fixture().await;
    let baseline = system_sites(f.system).into_iter().map(|site| site.id).collect();
    let mut legacy_cleanup = None;
    let result = crate::tests::catch_scenario(async {
        let geometry = model::distribution::EncounterPlacement {
            base_distance: 25000.0, jitter: 8000.0, vertical: 1200.0, angle_jitter: 0.18, wave_index: 1, total_plans: 1,
        };
        assert!(dist(geometry.offset(7, "guard"), [23393.763958182295, -1059.6, 1471.5324899067114]) < 1.0e-8,
            "the retained author's UTF-16 batch geometry must remain stable");
        let site = generated(&f).await;
        let _scene = warp(&mut f, &site).await;
        let entry = dungeons::definition(&site).unwrap().entry;
        gate(&mut f, &site, entry).await;
        park(&f, [site.pos[0] + 1_000_000.0, site.pos[1], site.pos[2]]).await;
        let definition = dungeons::definition(&site).unwrap();
        let roster = state().sites[&site.id].npcs.clone().unwrap();
        let stable = f.world.with(f.system, { let sde = f.sde.clone(); let roster = roster.clone(); move |actor|
            roster.into_iter().filter(|id| actor.ball(*id).is_some_and(|ball| stable_npc(&sde, ball.type_id))).collect::<Vec<_>>() }).await.unwrap();
        let (dead, survivor) = (stable[0], stable[1]);
        use crate::services::combat::damage::{apply_damage_guarded, DamageSource};
        use infinity_service::facts::FactOrigin;
        let source = f.world.with(f.system, move |actor| actor.prepare_body_combat_source(dead, None, None, None, FactOrigin::Natural, |_| true)).await.unwrap().unwrap();
        let hit = apply_damage_guarded(&f.db, &f.world, f.system, survivor, [1.0, 0.0, 0.0, 0.0],
            DamageSource { facts: Some(source), ..Default::default() }, false, |_| true).await.unwrap().unwrap();
        assert!(hit.dealt > 0.0 && !hit.lethal);
        kill(&f, dead).await;
        let mut defeated = vec![dead];
        // Repair-capable hostiles intentionally block sleep. Defeat them through
        // combat and leave the non-repairing sentry cohort alive for restoration.
        for &id in roster.iter().filter(|id| !stable.contains(id)) {
            kill(&f, id).await;
            defeated.push(id);
        }
        let health = f.world.ball(f.system, survivor).await.unwrap().health;
        let info = system_info(&f.sde, f.system).unwrap();
        let mut taken = system_sites(f.system).into_iter().map(|site| site.target).collect();
        let hack = hack_site(infinity_storage::dao::exploration::next_site_id(&f.db).await.unwrap(), &f.sde, f.system, &info, true, &mut taken).unwrap().unwrap();
        save_site(&f.db, &hack).await.unwrap();
        state().sites.insert(hack.id, hack.clone());
        dungeons::install_regions(&f.world, &hack).await.unwrap();
        let _hack_scene = warp(&mut f, &hack).await;
        let container = state().sites[&hack.id].containers.as_ref().unwrap()[0];
        let claimed = infinity_storage::dao::exploration::claim_hacked_container(&f.db, hack.id, container).await.unwrap().unwrap();
        state().sites.get_mut(&hack.id).unwrap().hacked = claimed.hacked;
        let facts = |row: infinity_storage::dao::exploration::Site| (row.id, row.dungeon_id, row.target, row.pos, row.overlay_pos, row.containers, row.hacked, row.content_version);
        let before = facts(infinity_storage::dao::exploration::sites(&f.db, f.system).await.unwrap().into_iter().find(|row| row.id == hack.id).unwrap());
        let legacy_system = *f.sde.dungeons.systems_of_class(7).first().unwrap();
        let legacy_baseline = infinity_storage::dao::exploration::sites(&f.db, legacy_system).await.unwrap().into_iter().map(|row| row.id).collect();
        let info = system_info(&f.sde, legacy_system).unwrap();
        let mut taken = system_sites(legacy_system).into_iter().map(|site| site.target).collect();
        let mut legacy = hack_site(infinity_storage::dao::exploration::next_site_id(&f.db).await.unwrap(), &f.sde, legacy_system, &info, true, &mut taken).unwrap().unwrap();
        legacy.content_version = None; // An actual pre-upgrade persisted record, not an invalid-runtime bypass.
        legacy.in_space = true;
        let container_type = f.world.ball(f.system, container).await.unwrap().type_id;
        let legacy_container = infinity_storage::dao::exploration::insert_container(&f.db, container_type, legacy_system, legacy.pos).await.unwrap();
        legacy.containers = Some(vec![legacy_container]);
        legacy.hacked = vec![legacy_container];
        save_site(&f.db, &legacy).await.unwrap();
        legacy_cleanup = Some((legacy_system, legacy_baseline));
        f.world.system(legacy_system).await.unwrap();
        let bound = infinity_storage::dao::exploration::sites(&f.db, legacy_system).await.unwrap().into_iter().find(|row| row.id == legacy.id).unwrap();
        assert_eq!(bound.content_version, hack.content_version);
        assert_eq!(bound.dungeon_id, legacy.dungeon_id);
        assert_eq!((bound.pos, bound.overlay_pos, bound.target, bound.containers, bound.hacked),
            (legacy.pos, legacy.overlay_pos, legacy.target.clone(), legacy.containers.clone(), legacy.hacked.clone()));
        let path = root.join("content/exploration_dungeons/data/policy.json");
        let mut payload: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let old = payload["version"].as_str().unwrap().to_owned();
        let next = format!("{old}/consumer-{}", crate::handshake::random_u64());
        payload["version"] = serde_json::json!(next);
        payload["sites"][site.dungeon_id.unwrap().to_string()]["notes"].as_array_mut().unwrap().push(serde_json::json!("new authored revision"));
        std::fs::write(&path, serde_json::to_vec(&payload).unwrap()).unwrap();
        let registration = root.join("exploration_dungeons.lua");
        std::fs::write(&registration, std::fs::read_to_string(&registration).unwrap().replace(&old, &next)).unwrap();
        f.client.login.role = infinity_core::consts::GM_ROLES;
        assert_eq!(crate::lua::command(&mut f.client, "lua", &["reload".into()]).await.unwrap().unwrap(), infinity_core::messages::gm::LUA_RELOADED);
        assert_eq!(crate::lua::content_policy(model::NAMESPACE).unwrap().version(), next);
        assert_eq!(infinity_storage::dao::exploration::bind_content(&f.db, legacy.id, &next).await.unwrap(), old,
            "a stale competing first-bind candidate cannot replace the persisted version");
        assert_eq!(site.content_version.as_deref(), Some(old.as_str()));
        assert!(!dungeons::definition(&site).unwrap().notes.iter().any(|note| note == "new authored revision"));
        f.world.unobserve(f.owner);
        f.world.unregister_pilot_generation(f.owner, None);
        f.world.remove_ball(f.system, f.ship).await.unwrap();
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                f.world.unload_idle_systems().await.unwrap();
                if f.world.with(f.system, |_| ()).await.is_none() { break; }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }).await.expect("strict actor stop with real marked NPC groups");
        assert!(state().loaded.contains(&f.system), "warm process index deliberately remains loaded");
        ensure_loaded(&f.db, &f.world, f.system).await.unwrap();
        // Place the returning real pilot in the restored cohort's grid before
        // asking for its first scene; the last hacked site is a different grid.
        let near = f.world.ball(f.system, survivor).await.unwrap().pos;
        let pos = [near[0] + 1000.0, near[1], near[2]];
        install_pilot(&f, pos).await;
        f.world.register_pilot(f.owner, f.client.notify_tx.clone());
        let (tx, mut delivered) = tokio::sync::mpsc::unbounded_channel();
        f.world.observe(f.system, f.owner, f.ship, tx).await.unwrap();
        let bag = set_state_bag(&mut delivered);
        let Some(Value::List(slims)) = infinity_service::values::value_field(&bag, "slims").cloned() else { panic!("initial slims") };
        let ids: Vec<_> = slims.iter().filter_map(|slim| infinity_service::values::value_field(slim, "itemID").and_then(Value::as_int)).collect();
        assert!(ids.contains(&survivor) && defeated.iter().all(|id| !ids.contains(id)), "the first SetState already contains only surviving cohort members");
        let Some(Value::Tuple(layers)) = infinity_service::values::value_field(&bag, "damageState").and_then(|value| match value {
            Value::Dict(rows) => rows.iter().find(|(key, _)| *key == Value::Int(survivor)).map(|(_, value)| value.clone()), _ => None,
        }) else { panic!("initial survivor damageState") };
        let (Value::Tuple(shield), Value::Float(armor), Value::Float(hull)) = (&layers[0], layers[1].clone(), layers[2].clone()) else { panic!("damage layers") };
        let Some(&Value::Float(shield_now)) = shield.first() else { panic!("shield fraction") };
        assert_eq!((shield_now, armor, hull), (health[0], health[1], health[2]));
        let point = std::array::from_fn(|axis| site.pos[axis] + (definition.rooms[0].bounds[0][axis] + definition.rooms[0].bounds[1][axis]) / 2.0);
        assert!(f.world.with(f.system, move |actor| actor.dungeon_restricts_deployment(point)).await.unwrap());
        assert!(f.world.ball(f.system, dead).await.is_none());
        assert_eq!(f.world.ball(f.system, survivor).await.unwrap().health, health);
        arrive(&f.db, &f.world, f.account, f.system, site.id).await.unwrap();
        assert_eq!(state().sites[&site.id].npcs, Some(roster.clone()), "a warm arrival must not append a replacement cohort");
        let live = f.world.with(f.system, { let roster = roster.clone(); move |actor| roster.into_iter().filter(|id| actor.is_npc(*id)).collect::<Vec<_>>() }).await.unwrap();
        assert_eq!(live, roster.into_iter().filter(|id| !defeated.contains(id)).collect::<Vec<_>>());
        let after = facts(infinity_storage::dao::exploration::sites(&f.db, f.system).await.unwrap().into_iter().find(|row| row.id == hack.id).unwrap());
        assert_eq!(after, before, "cold actor must not rewrite coordinates, version, containers or player claims");
        assert!(state().sites[&hack.id].hacked.contains(&container));
        assert_eq!(dungeons::definition(&site).unwrap().notes, definition.notes);
        f.world.system(legacy_system).await.unwrap();
        let restored = infinity_storage::dao::exploration::sites(&f.db, legacy_system).await.unwrap().into_iter().find(|row| row.id == legacy.id).unwrap();
        assert_eq!(restored.content_version.as_deref(), Some(old.as_str()));
        assert_eq!(restored.dungeon_id, legacy.dungeon_id);
        assert_eq!((restored.pos, restored.overlay_pos, restored.target, restored.containers, restored.hacked),
            (legacy.pos, legacy.overlay_pos, legacy.target, legacy.containers, legacy.hacked));
        assert_eq!(f.world.ball(legacy_system, legacy_container).await.unwrap().pos, legacy.pos);
    }).await;
    if let Some((system, baseline)) = legacy_cleanup { cleanup(&f, system, &baseline).await; }
    cleanup(&f, f.system, &baseline).await;
    f.cleanup().await;
    std::fs::remove_dir_all(root).unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "real converted mod, dedicated SDE database; run this exact test in its own process"]
async fn whole_hacking_site_retains_both_successful_hackers_and_journals_once() {
    let (mut f, root) = fixture().await;
    let baseline = system_sites(f.system).into_iter().map(|site| site.id).collect();
    let (other, _) = f.add_pilot().await;
    let result = crate::tests::catch_scenario(async {
        let info = system_info(&f.sde, f.system).unwrap();
        let mut taken = system_sites(f.system).into_iter().map(|site| site.target).collect();
        let site = hack_site(infinity_storage::dao::exploration::next_site_id(&f.db).await.unwrap(), &f.sde, f.system, &info, true, &mut taken).unwrap().unwrap();
        save_site(&f.db, &site).await.unwrap();
        state().sites.insert(site.id, site.clone());
        dungeons::install_regions(&f.world, &site).await.unwrap();
        let _scene = warp(&mut f, &site).await;
        let containers = state().sites[&site.id].containers.clone().unwrap();
        assert!(containers.len() >= 2, "deployed whole-site fixture needs multiple mandatory cans");
        let context = FactContext { corporation_id: None, alliance_id: None, faction_id: None,
            ship_id: None, ship_type_id: None, system_id: Some(f.system), station_id: None, origin: FactOrigin::Natural };
        container_hacked(&f.db, &f.world, containers[0], f.owner, context.clone()).await.unwrap();
        assert!(site_completions(&f.db, site.id).await.is_empty(), "one successful can is not the whole site");
        // Ordinary scene persistence must not erase an earlier successful hacker.
        persist(&f.db, site.id).await.unwrap();
        for &container in &containers[1..] {
            container_hacked(&f.db, &f.world, container, other, context.clone()).await.unwrap();
        }
        container_hacked(&f.db, &f.world, containers[0], other, context).await.unwrap();
        let mut expected = vec![f.owner, other];
        expected.sort_unstable();
        let completed = site_completions(&f.db, site.id).await;
        assert_eq!(completed.len(), 1, "replayed successful can never completes a site twice");
        assert!(matches!(&completed[0], crate::lua::events::GameEvent::ExplorationSiteCompleted {
            participants, kind: infinity_service::facts::SiteKind::Relic, ..
        } if participants == &expected));
    }).await;
    cleanup(&f, f.system, &baseline).await;
    f.cleanup().await;
    std::fs::remove_dir_all(root).unwrap();
    result.unwrap();
}
