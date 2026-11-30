//! First real industrial-invulnerability consumer.
//! One genuine module burns, lands all twelve collections with live 58 at −100,
//! and the isolated −50 binding halves native max speed. Receiver expiry restores both.
//! The process starts one real Lua host against a fixture-owned bundle; the
//! global host can be initialized once.
use std::sync::atomic::Ordering;
use super::*;
use infinity_storage::dao::items::dogma as item_dogma;
use infinity_core::hash::sha256_hex;
use crate::services::effects::tests::fixture as effects_fixture;
use infinity_core::consts::dogma::{ATTR_BUFF_DURATION, ATTR_HULL_DAMAGE, ATTR_MAX_LOCKED_TARGETS, ATTR_MAX_RANGE,
    ATTR_MAX_TARGET_RANGE, ATTR_MAX_VELOCITY, ATTR_MODULE_DURATION, ATTR_REACTIVATION_DELAY, ATTR_SCAN_RESOLUTION,
    ATTR_STRUCTURE_HP, EFFECT_INDUSTRIAL_INVULNERABILITY};
use infinity_core::consts::{GROUP_HARVESTABLE_CLOUD, GROUP_ICE};

const MODULE_TYPE: i32 = 42522;
const APPROVED: [(i32, f64); 12] = [
    (8, -99.99), (9, -90.0), (58, -100.0), (59, 1.0), (61, 1.0), (56, 100.0),
    (3, -50.0), (4, 100.0), (55, -75.0), (5, 1.0), (6, 1.0), (57, 1.0),
];

mod fixture;
mod real_consumers;

fn dbuff_entries(args: &[marshal::Value]) -> Vec<(i64, f64)> {
    let Some(marshal::Value::List(rows)) = args.get(1) else { return Vec::new() };
    rows.iter().filter_map(|row| {
        let marshal::Value::Tuple(pair) = row else { return None };
        let id = pair.first().and_then(marshal::Value::as_int)?;
        let marshal::Value::Tuple(value) = pair.get(1)? else { return None };
        Some((id, value.first().and_then(marshal::Value::as_float)?))
    }).collect()
}

/// The loader's adaptation envelope around the authored panic root. The
/// registration reads this published family and compiles the inner object.
fn panic_dataset() -> Vec<u8> {
    let authored = serde_json::json!({
        "revision": "panic-postpercent-100",
        "provenance": "fixture payload",
        "values": {"8": -99.99, "9": -90.0, "58": -100.0, "59": 1.0, "61": 1.0, "56": 100.0,
            "3": -50.0, "4": 100.0, "55": -75.0, "5": 1.0, "6": 1.0, "57": 1.0},
    });
    serde_json::to_vec(&serde_json::json!({
        "schema": "cfsd-adaptation-dataset", "schema_version": 1, "client_build": "test", "source_resource": "test",
        "records": [{"key": "", "data": {"_key": 1, "authored": authored}}],
    })).expect("panic dataset")
}

pub(super) struct ContentHost {
    pub(super) root: std::path::PathBuf,
    version: String,
}

impl Drop for ContentHost {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
}

/// The temp root and its unique package version exist before any host call.
fn content_fixture() -> ContentHost {
    let unique = format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_nanos());
    let root = std::env::temp_dir().join(format!("infinity-panic-host-{unique}"));
    std::fs::create_dir_all(&root).expect("fixture root");
    ContentHost { root, version: format!("fixture-{unique}") }
}

/// Fill the owned fixture and start the one real host. A failure leaves the
/// caller's root in place.
async fn start_content(host: &ContentHost, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, world: &std::sync::Arc<crate::space::World>) {
    let scripts = host.root.join("scripts");
    let policy = scripts.join("content/industrial_invulnerability");
    let data = host.root.join("data");
    std::fs::create_dir_all(&policy).expect("policy dir");
    crate::services::tests::fixture::install_required_killmark_content(&scripts);
    let family = "industrialinvulnerability";
    let bytes = panic_dataset();
    let datasets = serde_json::json!({family: {"path": format!("datasets/{family}.json"), "records": 1, "sha256": sha256_hex(&bytes)}});
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schema": "infinity-content", "schema_version": 2, "client_build": "test",
        "sources": {"fixture/panic.json": {"sha256": "0".repeat(64), "bytes": 1}},
        "datasets": datasets,
    })).expect("manifest");
    let digest = sha256_hex(&manifest);
    let bundle = data.join("test").join(&digest);
    std::fs::create_dir_all(bundle.join("datasets")).expect("bundle");
    std::fs::write(bundle.join("manifest.json"), &manifest).expect("manifest");
    std::fs::write(bundle.join("datasets").join(format!("{family}.json")), &bytes).expect("dataset");
    std::fs::write(data.join("current"), format!("test/{digest}\n")).expect("pointer");
    let mut wrapper = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/industrial_invulnerability.lua")).to_owned();
    wrapper = wrapper.replacen("content_version = '1'", &format!("content_version = '{}'", host.version), 1);
    std::fs::write(scripts.join("industrial_invulnerability.lua"), wrapper).expect("wrapper");
    std::fs::write(policy.join("policy.lua"), include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/industrial_invulnerability/policy.lua"))).expect("policy");
    let mut config = infinity_config::Config::default();
    config.lua.scripts_dir = scripts.to_string_lossy().into_owned();
    config.lua.content_data_dir = Some(data.to_string_lossy().into_owned());
    let hub = crate::chat::Hub::new(&config.chat.domain, db.clone(), world.clone());
    crate::lua::initialize_content(&config.lua, db, sde).await.expect("content catalogue");
    crate::lua::start(&config, db, &std::sync::Arc::clone(sde), world, &hub).await.expect("lua host");
}

fn note(prior: &mut Option<String>, label: &str, error: impl std::fmt::Debug) {
    *prior = Some(match prior.take() {
        Some(earlier) => format!("{label}: {error:?}; prior {earlier}"),
        None => format!("{label}: {error:?}"),
    });
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially, one Lua host per process"]
async fn panic_self_pulse_burns_changes_native_speed_and_expires() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let effect = EFFECT_INDUSTRIAL_INVULNERABILITY;
    let data = sde.types.get(MODULE_TYPE).expect("42522");
    assert!(data.effects().iter().any(|row| row.effect_id == effect), "42522 does not declare the effect");
    let duration_attr = sde.dogma.effect(effect).and_then(|row| row.duration_attribute_id).expect("duration");
    assert_eq!(duration_attr, ATTR_MODULE_DURATION, "2788 is the module duration");
    let range = data.attribute(ATTR_MAX_RANGE).unwrap_or(0.0);
    let hp = data.attribute(ATTR_STRUCTURE_HP).expect("module hp");
    assert!(range.is_finite() && range > 0.0 && (hp - range).abs() > 1.0, "54 is range, not hp");
    let attrs = [(duration_attr, 1_500.0), (ATTR_BUFF_DURATION, 2_000.0), (ATTR_REACTIVATION_DELAY, 3_000.0)];
    let mut scene = fixture::Scene::open();
    let result = crate::tests::catch_scenario(async {
        let space = in_space(&db, &sde, MODULE_TYPE, effect, &attrs, &[], None, None).await;
        scene.adopt(space);
        scene.start(&db, &sde).await;
        let (system, module, ship, character) = { let space = scene.space(); (space.system, space.module, space.fixture.ship, space.fixture.character) };
        scene.own_field(system, ship);
        let space = scene.space();
        let center = space.client.world.ball(system, ship).await.expect("ship ball").pos;
        let rocks = crate::services::mining::grow_field(&db, &space.client.world, system, ship, center, crate::space::asteroids::Field::Ore, 1.0, false)
            .await.expect("grow ore");
        let rock = *rocks.first().expect("generated ore");
        let ball = space.client.world.ball(system, rock).await.expect("rock ball");
        let group = sde.types.get(ball.type_id).and_then(|ty| ty.group_id).expect("rock group");
        assert!(group != GROUP_ICE && group != GROUP_HARVESTABLE_CLOUD, "generated rock is not ore");
        for (item, attribute, value) in [(ship, ATTR_MAX_TARGET_RANGE, 1e9), (ship, ATTR_SCAN_RESOLUTION, 1e9), (ship, ATTR_MAX_LOCKED_TARGETS, 10.0)] {
            item_dogma::set_override(&db, item, attribute, value).await.unwrap();
        }
        effects_fixture::publish_fit(&db, &space.client.world, system, character, ship).await;
        let position = ball.pos;
        space.client.world.with(system, move |s| s.set_ball_position(ship, position, |_, _| true)).await.expect("position");
        assert!(space.client.world.after(system, 100).await, "actor stopped");
        let cx = crate::services::combat::Ctx { db: db.clone(), world: space.client.world.clone(), notify: space.client.notify_tx.clone(),
            char_id: character, ship_id: ship, system_id: system };
        crate::services::combat::targeting_charges::add_target_ctx(&cx, rock, false).await.expect("lock");
        let mut locked = false;
        for _ in 0..300 {
            if crate::services::combat::targeting_charges::targets_of(character).contains(&rock) { locked = true; break; }
            assert!(space.client.world.after(system, 100).await, "actor stopped while locking");
        }
        assert!(locked, "ore lock did not complete");
        assert!(space.client.world.with(system, move |s| crate::services::effects::industrial_invulnerability::completed_ore_or_ice(s, character, rock)).await.expect("actor"));
        let before_speed = fitted_attr(&mut space.client, ship, ATTR_MAX_VELOCITY).await;
        let (ack, receipt) = tokio::sync::oneshot::channel();
        space.client.world.with(system, move |s| {
            s.refresh_projection_target(ship);
            s.queue_destiny_flush(ack);
        }).await.expect("actor");
        receipt.await.expect("fitting kinematics published");
        let before_ball = space.client.world.ball(system, ship).await.expect("ship").max_vel;
        assert!((f64::from(before_ball) - before_speed).abs() < 1.0, "fitted speed published before activation: native {before_ball} fitted {before_speed}");
        let before_hp = fitted_attr(&mut space.client, module, ATTR_STRUCTURE_HP).await;
        let name = effect_name(&sde, effect);
        let activate = activate_args(&space, &name);
        assert!(matches!(activate.get(2), Some(marshal::Value::None)), "activation carries no target");
        let (destiny_tx, mut destiny_rx) = tokio::sync::mpsc::unbounded_channel();
        space.client.world.observe(system, character, ship, destiny_tx).await.expect("scene observer");
        effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await.expect("activate");
        until(&space.client.world, system, 5_000, || matches!(record(module), Record::Running)).await;
        let (generation, owner) = {
            let st = combat::state();
            let running = st.active_cycles.get(&module).expect("running record");
            let crate::services::combat::ActiveCycle::Running { generation, owner, effect: running_effect, ship: running_ship, .. } = running else { panic!("accepted record is not Running") };
            assert_eq!(*running_effect, i64::from(effect));
            assert_eq!(*running_ship, ship);
            assert_eq!(*owner, character);
            let active = st.active.get(&module).expect("original activation");
            assert!(std::sync::Arc::ptr_eq(&active.stop, generation), "Running generation is the activation arc");
            assert!(!generation.load(Ordering::Relaxed), "original generation still open");
            (generation.clone(), *owner)
        };
        assert_eq!(owner, character);
        assert!(active_effects(&mut space.client, module).await.contains(&i64::from(effect)), "fitted active bit");
        let burn = item_dogma::overrides(&db, module).await.unwrap().into_iter().find(|row| row.attribute_id == ATTR_HULL_DAMAGE).map(|row| row.value).expect("burn");
        assert!((burn - before_hp).abs() < 1e-6, "burn is module hp");
        let events = drain(&mut space.rx);
        assert_eq!(godma(&events, module, i64::from(effect), 1), 1, "one start");
        let dbuff = events.iter().rev().find(|(event, _)| event == "OnDbuffUpdated").expect("full dbuff");
        let entries = dbuff_entries(&dbuff.1);
        assert_eq!(entries.len(), 12, "full twelve collections");
        for (id, value) in APPROVED {
            assert!(entries.iter().any(|&(got, amount)| got == i64::from(id) && (amount - value).abs() < 1e-9), "missing {id}={value}");
        }
        let after_speed = fitted_attr(&mut space.client, ship, ATTR_MAX_VELOCITY).await;
        assert!((after_speed - before_speed * 0.5).abs() < 1e-3, "isolated -50 halves velocity: {before_speed} -> {after_speed}");
        let mut native = before_ball;
        let mut published = false;
        for _ in 0..50 {
            native = space.client.world.ball(system, ship).await.expect("ship").max_vel;
            while let Ok(delivery) = destiny_rx.try_recv() {
                if matches!(&delivery, crate::space::SceneDelivery::Notify { event: "OnFleetStateChange", .. }) { continue; }
                for event in crate::space::system::tests::events::destiny(delivery) {
                    published |= native_speed_matches(&event, ship, after_speed);
                }
            }
            if published && (f64::from(native) - after_speed).abs() < 1.0 { break; }
            assert!(space.client.world.after(system, 100).await, "actor stopped while publishing speed");
        }
        assert!((f64::from(native) - after_speed).abs() < 1.0, "fresh native ball max speed {native} follows fitted {after_speed}");
        assert!(published, "destiny SetMaxSpeed publishes the halved speed");
        space.client.world.unobserve(character);
        until(&space.client.world, system, 8_000, || matches!(record(module), Record::Cooling { .. } | Record::None)).await;
        let mut restored_ball = native;
        for _ in 0..80 {
            restored_ball = space.client.world.ball(system, ship).await.expect("ship").max_vel;
            if (f64::from(restored_ball) - f64::from(before_ball)).abs() < 1.0 { break; }
            assert!(space.client.world.after(system, 100).await, "actor stopped while restoring");
        }
        assert!((f64::from(restored_ball) - f64::from(before_ball)).abs() < 1.0, "native speed restored: baseline native {before_ball} fitted {before_speed}; halved fitted {after_speed}; current native {restored_ball}; record {:?}", record(module));
        let restored = fitted_attr(&mut space.client, ship, ATTR_MAX_VELOCITY).await;
        assert!((restored - before_speed).abs() < 1e-3, "attribute 37 restored");
        let cleared = drain(&mut space.rx);
        let last = cleared.iter().rev().find(|(event, _)| event == "OnDbuffUpdated").expect("fresh reset");
        let cleared_entries = dbuff_entries(&last.1);
        assert_eq!(cleared_entries.len(), 0, "fresh full reset");
        assert!(cleared_entries.iter().all(|&(id, _)| id != 58), "58 absent");
        assert!(matches!(record(module), Record::Cooling { .. } | Record::None));
        assert!(generation.load(Ordering::Relaxed) || combat::state().active.get(&module).is_none_or(|active| !std::sync::Arc::ptr_eq(&active.stop, &generation)), "original generation reached its terminal");
        let stayed = item_dogma::overrides(&db, module).await.unwrap().into_iter().find(|row| row.attribute_id == ATTR_HULL_DAMAGE).map(|row| row.value);
        assert!(stayed.is_some_and(|value| (value - before_hp).abs() < 1e-6), "burn stays");
        space.client.world.unobserve(character);
    }).await;
    scene.close(&db, result).await;
}

/// One fresh source, owned before the next fallible step. A successful burn
/// consumes the module, so each positive uses its own source.
async fn adopt_source(scene: &mut fixture::Scene, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, effect: i32, attrs: &[(i32, f64)]) -> usize {
    let world = scene.world().expect("source");
    let system = scene.system().expect("source");
    let space = in_space(db, sde, MODULE_TYPE, effect, attrs, &[], Some(system), Some(&world)).await;
    scene.adopt(space)
}

async fn fit_lock(space: &mut InSpace, db: &crate::db::Db) {
    let (system, ship, character) = (space.system, space.fixture.ship, space.fixture.character);
    for (item, attribute, value) in [(ship, ATTR_MAX_TARGET_RANGE, 1e9), (ship, ATTR_SCAN_RESOLUTION, 1e9), (ship, ATTR_MAX_LOCKED_TARGETS, 10.0)] {
        item_dogma::set_override(db, item, attribute, value).await.unwrap();
    }
    effects_fixture::publish_fit(db, &space.client.world, system, character, ship).await;
}

async fn field_center(space: &InSpace) -> [f64; 3] {
    let (system, ship) = (space.system, space.fixture.ship);
    let (ack, receipt) = tokio::sync::oneshot::channel();
    let center = space.client.world.with(system, move |s| {
        let pos = s.ball(ship).expect("source").pos;
        s.queue_destiny_flush(ack);
        pos
    }).await.expect("actor");
    receipt.await.expect("source position published");
    center
}

/// Own the field id before publication so a committed field still cleans.
async fn grow(scene: &mut fixture::Scene, db: &crate::db::Db, field: i64, center: [f64; 3], kind: crate::space::asteroids::Field) -> Vec<i64> {
    let world = scene.world().expect("source");
    let system = scene.system().expect("source");
    scene.own_field(system, field);
    crate::services::mining::grow_field(db, &world, system, field, center, kind, 1.0, false).await.expect("grow field")
}

fn classify(sde: &infinity_sde::Sde, type_id: i32) -> (Option<i32>, Option<i32>) {
    let ty = sde.types.get(type_id).expect("rock type");
    (ty.category_id, ty.group_id)
}

async fn stored_quantity(db: &crate::db::Db, system: i64, rock: i64) -> i64 {
    db.query_one("SELECT quantity FROM game.asteroids WHERE system_id=$1 AND asteroid_id=$2", &[&system, &rock]).await.unwrap().get("quantity")
}

/// Zero the durable row, then project that committed quantity. The ball stays.
async fn deplete(space: &InSpace, db: &crate::db::Db, rock: i64) {
    let system = space.system;
    let have = stored_quantity(db, system, rock).await;
    assert!(have > 0, "depletion starts from a positive row");
    assert!(infinity_storage::dao::asteroids::take(db, rock, have, have).await.unwrap(), "canonical take");
    space.client.world.with(system, move |s| s.apply_mining_delivery(rock, 0)).await.expect("actor");
    assert!(space.client.world.with(system, move |s| s.rock_type(rock)).await.expect("actor").is_none(), "depleted rock is not minable");
    assert!(space.client.world.ball(system, rock).await.is_some(), "depletion keeps the ball");
}

async fn prove_rock(space: &InSpace, sde: &infinity_sde::Sde, rock: i64) -> (i32, Option<i32>, Option<i32>) {
    let system = space.system;
    let type_id = space.client.world.with(system, move |s| s.rock_type(rock).expect("resident positive rock")).await.expect("actor");
    let (category, group) = classify(sde, type_id);
    (type_id, category, group)
}
fn native_speed_matches(event: &marshal::Value, ship: i64, expected: f64) -> bool {
    let marshal::Value::Tuple(envelope) = event else { return false };
    let Some(marshal::Value::Tuple(call)) = envelope.get(1) else { return false };
    if call.first() != Some(&marshal::Value::str("SetMaxSpeed")) { return false; }
    let Some(marshal::Value::Tuple(args)) = call.get(1) else { return false };
    args.first() == Some(&marshal::Value::Int(ship))
        && args.get(1).and_then(marshal::Value::as_float).is_some_and(|speed| (speed - expected).abs() < 1.0)
}

/// Position applies on the next scene boundary. The receipt is that boundary, not a timer.
async fn place_at(world: &crate::space::World, system: i64, ship: i64, position: [f64; 3]) {
    let (ack, receipt) = tokio::sync::oneshot::channel();
    world.with(system, move |s| {
        s.set_ball_position(ship, position, |_, _| true);
        s.queue_destiny_flush(ack);
    }).await.expect("actor");
    receipt.await.expect("position published");
}

async fn wait_lock(world: &crate::space::World, system: i64, rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)>, character: i64, target: i64) {
    for _ in 0..300 {
        let noticed = drain(rx).iter().any(|(event, args)| event == "OnTarget" && args.first() == Some(&marshal::Value::str("add")) && args.get(1) == Some(&marshal::Value::Int(target)));
        if noticed && crate::services::combat::targeting_charges::targets_of(character).contains(&target) { return; }
        assert!(world.after(system, 100).await, "actor stopped while locking");
    }
    panic!("lock did not complete");
}

async fn lock_rock(space: &mut InSpace, db: &crate::db::Db, rock: i64) {
    let (system, ship, character) = (space.system, space.fixture.ship, space.fixture.character);
    let world = space.client.world.clone();
    let position = world.ball(system, rock).await.expect("rock ball").pos;
    place_at(&world, system, ship, position).await;
    let cx = crate::services::combat::Ctx { db: db.clone(), world: world.clone(), notify: space.client.notify_tx.clone(),
        char_id: character, ship_id: ship, system_id: system };
    crate::services::combat::targeting_charges::add_target_ctx(&cx, rock, false).await.expect("lock");
    wait_lock(&world, system, &mut space.rx, character, rock).await;
}

fn panic_entries(events: &[(String, Vec<marshal::Value>)]) -> Option<Vec<(i64, f64)>> {
    events.iter().rev().find(|(event, _)| event == "OnDbuffUpdated").map(|(_, args)| dbuff_entries(args))
}

async fn flush(world: &crate::space::World, system: i64) {
    let (ack, receipt) = tokio::sync::oneshot::channel();
    world.with(system, move |s| s.queue_destiny_flush(ack)).await.expect("actor");
    receipt.await.expect("scene prefix");
}

fn qualification_pulses(rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>, module: i64) -> usize {
    let mut pulses = 0;
    while let Ok(delivery) = rx.try_recv() {
        match delivery {
            delivery @ crate::space::SceneDelivery::Destiny(_) => {
                pulses += effects_fixture::module_fx_count(&crate::space::system::tests::events::destiny(delivery), module, 1);
            }
            crate::space::SceneDelivery::Notify { event: "OnFleetStateChange", args } => {
                assert!(matches!(args.as_slice(), [snapshot] if matches!(infinity_service::values::value_field(snapshot, "targetTags"), Some(marshal::Value::Dict(_)))), "fleet snapshot carries target tags");
            }
            crate::space::SceneDelivery::Notify { event, .. } => panic!("unexpected scene notify {event}"),
        }
    }
    pulses
}

/// The RPC returns before the actor rechecks the lock. Settle that prefix, then
/// read the qualification boundary: no burn, start, pulse or runtime collection.
async fn refused(space: &mut InSpace, db: &crate::db::Db, effect: i32, target: Option<i64>, label: &str) {
    let (system, module, ship, character) = (space.system, space.module, space.fixture.ship, space.fixture.character);
    let (online, phase) = space.client.world.with(system, move |s| (
        s.resident_fit(ship, |fit, _| fit.dogma.module_state(module)).flatten(),
        s.combat_phase(ship),
    )).await.expect("actor");
    assert_eq!(online, Some((true, false)), "{label} module is online and inactive");
    assert_eq!(phase, Some(crate::space::combat::CombatPhase::Live), "{label} source is live");
    assert!(item_dogma::overrides(db, module).await.unwrap().into_iter().all(|row| row.attribute_id != ATTR_HULL_DAMAGE), "{label} starts unburnt");
    assert!(matches!(record(module), Record::None), "{label} has no cooldown");
    if let Some(target) = target {
        assert!(!space.client.world.with(system, move |s| crate::services::effects::industrial_invulnerability::completed_ore_or_ice(s, character, target)).await.expect("actor"), "{label} target is not completed ore or ice");
    }
    assert!(!space.client.world.with(system, move |s| crate::services::effects::industrial_invulnerability::current_ore_or_ice(s, character)).await.expect("actor"), "{label} has no current ore or ice lock");
    let name = effect_name(&space.client.sde, effect);
    let activate = activate_args(space, &name);
    assert!(matches!(activate.get(2), Some(marshal::Value::None)), "{label} activation carries no target");
    let (destiny_tx, mut destiny_rx) = tokio::sync::mpsc::unbounded_channel();
    space.client.world.observe(system, character, ship, destiny_tx).await.expect("observer");
    effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await.expect("admission");
    until(&space.client.world, system, 8_000, || matches!(record(module), Record::None) && !combat::state().active.contains_key(&module)).await;
    flush(&space.client.world, system).await;
    let events = drain(&mut space.rx);
    let pulses = qualification_pulses(&mut destiny_rx, module);
    assert_eq!(godma(&events, module, i64::from(effect), 1), 0, "{label} publishes no start");
    assert_eq!(pulses, 0, "{label} publishes no module pulse");
    assert!(events.iter().filter(|(event, _)| event == "OnDbuffUpdated").all(|(_, args)| dbuff_entries(args).is_empty()), "{label} publishes no panic collections");
    let runtime = space.client.world.with(system, move |s| s.runtime_collection_state(infinity_dogma::runtime::RuntimeReceiverKey::Ship(ship))).await.expect("actor");
    assert!(runtime.is_empty(), "{label} lands no runtime collections");
    assert!(item_dogma::overrides(db, module).await.unwrap().into_iter().all(|row| row.attribute_id != ATTR_HULL_DAMAGE), "{label} writes no burn");
    assert!(!active_effects(&mut space.client, module).await.contains(&i64::from(effect)), "{label} fitted bit stays off");
    assert!(matches!(record(module), Record::None), "{label} stays uncooled");
    space.client.world.unobserve(character);
}

async fn accepted(space: &mut InSpace, db: &crate::db::Db, effect: i32, label: &str) {
    let (system, module, ship, character) = (space.system, space.module, space.fixture.ship, space.fixture.character);
    let before_hp = fitted_attr(&mut space.client, module, ATTR_STRUCTURE_HP).await;
    let name = effect_name(&space.client.sde, effect);
    let activate = activate_args(space, &name);
    let (destiny_tx, mut destiny_rx) = tokio::sync::mpsc::unbounded_channel();
    space.client.world.observe(system, character, ship, destiny_tx).await.expect("observer");
    effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await.expect("admission");
    let mut events = Vec::new();
    until(&space.client.world, system, 8_000, || { events.extend(drain(&mut space.rx)); matches!(record(module), Record::Running) }).await;
    let (owner, generation) = {
        let st = combat::state();
        let running = st.active_cycles.get(&module).expect("running");
        let crate::services::combat::ActiveCycle::Running { owner, effect: running_effect, ship: running_ship, generation, .. } = running else { panic!("{label} is not Running") };
        assert_eq!(*running_effect, i64::from(effect));
        assert_eq!(*running_ship, ship);
        let active = st.active.get(&module).expect("original activation");
        assert!(std::sync::Arc::ptr_eq(&active.stop, generation), "{label} Running generation is the activation");
        (*owner, generation.clone())
    };
    assert_eq!(owner, character, "{label} owner");
    assert!(!generation.load(std::sync::atomic::Ordering::Relaxed), "{label} generation still open");
    assert!(active_effects(&mut space.client, module).await.contains(&i64::from(effect)), "{label} fitted active");
    let burn = item_dogma::overrides(db, module).await.unwrap().into_iter().find(|row| row.attribute_id == ATTR_HULL_DAMAGE).map(|row| row.value).expect("burn");
    assert!((burn - before_hp).abs() < 1e-6, "{label} burns module hp");
    flush(&space.client.world, system).await;
    events.extend(drain(&mut space.rx));
    let pulses = qualification_pulses(&mut destiny_rx, module);
    assert_eq!(godma(&events, module, i64::from(effect), 1), 1, "{label} one start");
    let entries = panic_entries(&events).expect("full dbuff");
    assert_eq!(entries.len(), 12, "{label} full twelve collections");
    for (id, value) in APPROVED { assert!(entries.iter().any(|&(got, amount)| got == i64::from(id) && (amount - value).abs() < 1e-9), "{label} missing {id}={value}"); }
    let runtime = space.client.world.with(system, move |s| s.runtime_collection_state(infinity_dogma::runtime::RuntimeReceiverKey::Ship(ship))).await.expect("actor");
    assert_eq!(runtime.len(), 12, "{label} runtime collections");
    assert!(runtime.iter().any(|&(id, value, _)| id == 58 && (value + 100.0).abs() < 1e-9), "{label} live 58");
    let effect_data = space.client.sde.dogma.effect(effect).expect("effect data");
    if effect_data.guid.as_deref().filter(|guid| !guid.is_empty()).is_some() {
        assert!(pulses > 0, "{label} publishes the module pulse");
    } else {
        assert_eq!(pulses, 0, "{label} has no module pulse without a GUID");
    }
    space.client.world.unobserve(character);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially, one Lua host per process"]
async fn panic_requires_current_completed_ore_or_ice_lock_before_burn() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let effect = EFFECT_INDUSTRIAL_INVULNERABILITY;
    let data = sde.types.get(MODULE_TYPE).expect("42522");
    assert!(data.effects().iter().any(|row| row.effect_id == effect), "42522 declares the effect");
    let duration = sde.dogma.effect(effect).and_then(|row| row.duration_attribute_id).expect("duration");
    assert_eq!(duration, ATTR_MODULE_DURATION, "2788 is the module duration");
    let range = data.attribute(ATTR_MAX_RANGE).unwrap_or(0.0);
    let hp = data.attribute(ATTR_STRUCTURE_HP).expect("module hp");
    assert!(range.is_finite() && range > 0.0 && (hp - range).abs() > 1.0, "54 is range, not hp");
    let attrs = [(duration, 1_500.0), (ATTR_BUFF_DURATION, 60_000.0), (ATTR_REACTIVATION_DELAY, 3_000.0)];
    let unrelated_effect = infinity_core::consts::dogma::EFFECT_SHIELD_BOOSTING;
    let unrelated_type = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(infinity_core::consts::CATEGORY_MODULE)
        && ty.effects().iter().any(|row| row.effect_id == unrelated_effect && row.is_default)
        && crate::services::effects::registry::resolve(&sde, unrelated_effect).is_some_and(|resolved| resolved.manually_activatable())
        && crate::services::effects::fitting::rack(&sde.types, ty.type_id).is_some()).map(|ty| ty.type_id).expect("published shield booster");
    let unrelated_duration = sde.dogma.effect(unrelated_effect).and_then(|row| row.duration_attribute_id).expect("shield duration");
    let unrelated_attrs = [(unrelated_duration, 1_500.0)];
    let mut scene = fixture::Scene::open();
    let result = crate::tests::catch_scenario(async {
        let host_source = in_space(&db, &sde, MODULE_TYPE, effect, &attrs, &[], None, None).await;
        scene.adopt(host_source);
        scene.start(&db, &sde).await;
        let ore_index = adopt_source(&mut scene, &db, &sde, effect, &attrs).await;
        fit_lock(scene.at(ore_index), &db).await;
        let center = field_center(scene.at(ore_index)).await;
        let ore_ship = scene.at(ore_index).fixture.ship;
        let ore = *grow(&mut scene, &db, ore_ship, center, crate::space::asteroids::Field::Ore).await.first().expect("ore");
        let (_, ore_category, ore_group) = prove_rock(scene.at(ore_index), &sde, ore).await;
        assert_eq!(ore_category, Some(infinity_core::consts::CATEGORY_ASTEROID), "ore category");
        assert!(ore_group != Some(GROUP_ICE) && ore_group != Some(GROUP_HARVESTABLE_CLOUD), "generated ore");
        lock_rock(scene.at(ore_index), &db, ore).await;
        let (ore_character, ore_system) = { let space = scene.at(ore_index); (space.fixture.character, space.system) };
        assert!(scene.at(ore_index).client.world.with(ore_system, move |s| crate::services::effects::industrial_invulnerability::completed_ore_or_ice(s, ore_character, ore)).await.expect("actor"), "completed ore");
        accepted(scene.at(ore_index), &db, effect, "ore").await;

        let ice_index = adopt_source(&mut scene, &db, &sde, effect, &attrs).await;
        fit_lock(scene.at(ice_index), &db).await;
        let ice_ship = scene.at(ice_index).fixture.ship;
        let ice = *grow(&mut scene, &db, ice_ship, center, crate::space::asteroids::Field::Ice).await.first().expect("ice");
        let (_, _, ice_group) = prove_rock(scene.at(ice_index), &sde, ice).await;
        assert_eq!(ice_group, Some(GROUP_ICE), "generated ice");
        lock_rock(scene.at(ice_index), &db, ice).await;
        let (ice_character, ice_system) = { let space = scene.at(ice_index); (space.fixture.character, space.system) };
        assert!(scene.at(ice_index).client.world.with(ice_system, move |s| crate::services::effects::industrial_invulnerability::completed_ore_or_ice(s, ice_character, ice)).await.expect("actor"), "completed ice");
        accepted(scene.at(ice_index), &db, effect, "ice").await;

        let bare = adopt_source(&mut scene, &db, &sde, effect, &attrs).await;
        fit_lock(scene.at(bare), &db).await;
        refused(scene.at(bare), &db, effect, None, "no lock").await;

        let decorative_index = adopt_source(&mut scene, &db, &sde, effect, &attrs).await;
        fit_lock(scene.at(decorative_index), &db).await;
        let decorative_system = scene.at(decorative_index).system;
        let world = scene.world().expect("source");
        let candidates: Vec<(i64, i32)> = sde.map.celestials(decorative_system).filter_map(|body| {
            let type_id = i32::try_from(body.type_id?).ok()?;
            sde.types.get(type_id).is_some_and(|ty| ty.category_id != Some(infinity_core::consts::CATEGORY_ASTEROID)).then_some((body.item_id, type_id))
        }).collect();
        let decorative = world.with(decorative_system, move |s| candidates.into_iter().find(|(id, _)| s.ball(*id).is_some())).await.expect("actor").expect("loaded non-asteroid celestial").0;
        let (decorative_type, placed) = { let ball = world.ball(decorative_system, decorative).await.expect("native celestial"); (ball.type_id, ball.pos) };
        assert_ne!(sde.types.get(decorative_type).and_then(|ty| ty.category_id), Some(infinity_core::consts::CATEGORY_ASTEROID), "native celestial is not an asteroid");
        let decorative_ship = scene.at(decorative_index).fixture.ship;
        place_at(&world, decorative_system, decorative_ship, placed).await;
        lock_rock(scene.at(decorative_index), &db, decorative).await;
        let decorative_character = scene.at(decorative_index).fixture.character;
        assert!(crate::services::combat::targeting_charges::targets_of(decorative_character).contains(&decorative), "decorative lock completed");
        refused(scene.at(decorative_index), &db, effect, Some(decorative), "decorative").await;

        let gas_index = adopt_source(&mut scene, &db, &sde, effect, &attrs).await;
        fit_lock(scene.at(gas_index), &db).await;
        let gas_field = scene.at(gas_index).fixture.ship;
        let gas = *grow(&mut scene, &db, gas_field, center, crate::space::asteroids::Field::Gas).await.first().expect("gas");
        let (_, _, gas_group) = prove_rock(scene.at(gas_index), &sde, gas).await;
        assert_eq!(gas_group, Some(GROUP_HARVESTABLE_CLOUD), "generated gas");
        lock_rock(scene.at(gas_index), &db, gas).await;
        let (gas_character, gas_system) = { let space = scene.at(gas_index); (space.fixture.character, space.system) };
        assert!(!scene.at(gas_index).client.world.with(gas_system, move |s| crate::services::effects::industrial_invulnerability::completed_ore_or_ice(s, gas_character, gas)).await.expect("actor"), "gas is not ore or ice");
        refused(scene.at(gas_index), &db, effect, Some(gas), "gas").await;

        let depleted_index = adopt_source(&mut scene, &db, &sde, effect, &attrs).await;
        fit_lock(scene.at(depleted_index), &db).await;
        let depleted_field = scene.at(depleted_index).fixture.ship;
        let depleted = *grow(&mut scene, &db, depleted_field, center, crate::space::asteroids::Field::Ore).await.first().expect("depleted ore");
        prove_rock(scene.at(depleted_index), &sde, depleted).await;
        lock_rock(scene.at(depleted_index), &db, depleted).await;
        deplete(scene.at(depleted_index), &db, depleted).await;
        let (depleted_character, depleted_system) = { let space = scene.at(depleted_index); (space.fixture.character, space.system) };
        assert!(crate::services::combat::targeting_charges::targets_of(depleted_character).contains(&depleted), "depletion keeps the completed lock");
        assert!(!scene.at(depleted_index).client.world.with(depleted_system, move |s| crate::services::effects::industrial_invulnerability::completed_ore_or_ice(s, depleted_character, depleted)).await.expect("actor"), "depleted ore fails the reader");
        refused(scene.at(depleted_index), &db, effect, Some(depleted), "depleted").await;

        let removed_index = adopt_source(&mut scene, &db, &sde, effect, &attrs).await;
        fit_lock(scene.at(removed_index), &db).await;
        let removed_field = scene.at(removed_index).fixture.ship;
        let removed = *grow(&mut scene, &db, removed_field, center, crate::space::asteroids::Field::Ice).await.first().expect("removed ice");
        let (_, _, removed_group) = prove_rock(scene.at(removed_index), &sde, removed).await;
        assert_eq!(removed_group, Some(GROUP_ICE), "removed target starts as ice");
        lock_rock(scene.at(removed_index), &db, removed).await;
        let removed_character = scene.at(removed_index).fixture.character;
        assert!(crate::services::combat::targeting_charges::targets_of(removed_character).contains(&removed), "lock completed before removal");
        let (removed_world, removed_system) = (scene.world().expect("source"), scene.system().expect("source"));
        crate::services::drones::tests::resources::remove_fixture_rock(&db, &removed_world, removed_system, removed_field, removed).await.expect("remove locked ice");
        assert!(removed_world.ball(removed_system, removed).await.is_none(), "removed ball is gone");
        refused(scene.at(removed_index), &db, effect, Some(removed), "removed").await;

        let stale_index = adopt_source(&mut scene, &db, &sde, effect, &attrs).await;
        let stale_field = scene.at(stale_index).fixture.ship;
        let stale = *grow(&mut scene, &db, stale_field, center, crate::space::asteroids::Field::Ore).await.first().expect("stale ore");
        let (stale_type, stale_radius, stale_pos) = {
            let space = scene.at(stale_index);
            let ball = space.client.world.ball(space.system, stale).await.expect("stale ball");
            (ball.type_id, f64::from(ball.radius), ball.pos)
        };
        let (stale_world, stale_system, stale_ship, stale_character) = {
            let space = scene.at(stale_index);
            (space.client.world.clone(), space.system, space.fixture.ship, space.fixture.character)
        };
        let hull = stale_world.ball(stale_system, stale_ship).await.expect("source").type_id;
        item_dogma::set_override(&db, stale_ship, ATTR_MAX_TARGET_RANGE, 1e9).await.unwrap();
        item_dogma::set_override(&db, stale_ship, ATTR_MAX_LOCKED_TARGETS, 10.0).await.unwrap();
        effects_fixture::publish_fit(&db, &stale_world, stale_system, stale_character, stale_ship).await;
        let fitted_scan = stale_world.with(stale_system, move |s| s.resident_fit(stale_ship, |fit, _| fit.dogma.value(infinity_dogma::Key::Ship, ATTR_SCAN_RESOLUTION))).await.expect("actor").expect("fit");
        let signature = sde.types.get(stale_type).and_then(|ty| ty.attribute(infinity_core::consts::dogma::ATTR_SIGNATURE_RADIUS)).unwrap_or(stale_radius);
        let delay = crate::space::lock_time_ms(fitted_scan, signature);
        assert!(delay >= 500, "native hull {hull} scan leaves a real pending window: scan {fitted_scan} signature {signature} delay {delay}");
        place_at(&stale_world, stale_system, stale_ship, stale_pos).await;
        let admitted = {
            let space = scene.at(stale_index);
            let pending = effects_fixture::dogma_call(&mut space.client, "AddTarget", &[marshal::Value::Int(stale)]).await.expect("public pending lock");
            let marshal::Value::Tuple(words) = pending else { panic!("AddTarget returns a tuple") };
            assert_eq!(words.len(), 2, "AddTarget returns exactly two values");
            assert_eq!(words.first(), Some(&marshal::Value::Bool(true)), "original attempt is pending");
            assert!(matches!(words.get(1), Some(marshal::Value::List(targets)) if targets.is_empty()), "fresh source has no completed locks");
            assert!(!crate::services::combat::targeting_charges::targets_of(stale_character).contains(&stale), "admission adds no completed lock");
            stale_world.with(stale_system, |s| s.now_ms()).await.expect("actor")
        };
        crate::services::drones::tests::resources::remove_fixture_rock(&db, &stale_world, stale_system, stale_field, stale).await.expect("remove pending target");
        let bound = admitted.saturating_add(i64::try_from(delay).unwrap_or(i64::MAX));
        let mut prefix = Vec::new();
        loop {
            prefix.extend(drain(&mut scene.at(stale_index).rx));
            let now = stale_world.with(stale_system, |s| s.now_ms()).await.expect("actor");
            if now > bound { break; }
            assert!(stale_world.after(stale_system, 100).await, "actor stopped before the original lock deadline");
        }
        flush(&stale_world, stale_system).await;
        prefix.extend(drain(&mut scene.at(stale_index).rx));
        let added = prefix.iter().any(|(event, args)| event == "OnTarget" && args.first() == Some(&marshal::Value::str("add")) && args.get(1) == Some(&marshal::Value::Int(stale)));
        let mut failed = 0;
        for (event, args) in &prefix {
            if event == crate::client::TARGET_LOCK_FAILED {
                failed += 1;
                assert!(matches!(args.as_slice(),
                    [marshal::Value::Int(character), marshal::Value::Int(target), marshal::Value::Int(low), marshal::Value::Int(high)]
                    if *character == stale_character && *target == stale
                        && u32::try_from(*low).is_ok() && u32::try_from(*high).is_ok()),
                    "internal pending-failure request has the original character, target and u32 attempt words");
            }
        }
        assert!(!added, "original callback publishes no add");
        assert_eq!(failed, 1, "one internal pending-failure request");
        assert!(!crate::services::combat::targeting_charges::targets_of(stale_character).contains(&stale), "deadline passes with no completed lock");
        refused(scene.at(stale_index), &db, effect, Some(stale), "stale").await;

        let unrelated_index = {
            let world = scene.world().expect("source");
            let system = scene.system().expect("source");
            let space = in_space(&db, &sde, unrelated_type, unrelated_effect, &unrelated_attrs, &[], Some(system), Some(&world)).await;
            scene.adopt(space)
        };
        {
            let space = scene.at(unrelated_index);
            let (system, module, character) = (space.system, space.module, space.fixture.character);
            assert!(!space.client.world.with(system, move |s| crate::services::effects::industrial_invulnerability::current_ore_or_ice(s, character)).await.expect("actor"), "unrelated source has no ore or ice lock");
            let name = effect_name(&sde, unrelated_effect);
            let activate = activate_args(space, &name);
            effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await.expect("unrelated admission");
            let mut events = Vec::new();
            until(&space.client.world, system, 8_000, || { events.extend(drain(&mut space.rx)); godma(&events, module, i64::from(unrelated_effect), 1) == 1 }).await;
            flush(&space.client.world, system).await;
            events.extend(drain(&mut space.rx));
            assert_eq!(godma(&events, module, i64::from(unrelated_effect), 1), 1, "unrelated module starts without an ore or ice lock");
            assert!(item_dogma::overrides(&db, module).await.unwrap().into_iter().all(|row| row.attribute_id != ATTR_HULL_DAMAGE), "unrelated activation does not burn");
        }
    }).await;
    scene.close(&db, result).await;
}
