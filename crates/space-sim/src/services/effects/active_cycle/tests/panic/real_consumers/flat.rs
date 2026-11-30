use super::*;
use super::super as panic;
use infinity_dogma::{runtime::RuntimeReceiverKey};
use infinity_core::consts::dogma::*;

fn pod_items(args: &[Value], target: i64) -> Option<&[Value]> {
    if args.first() != Some(&Value::Int(target)) { return None; }
    let Some(Value::Reduce { data, .. }) = args.get(1) else { panic!("DOT set") };
    let Value::Tuple(outer) = &**data else { panic!("DOT set envelope") };
    let Some(Value::Tuple(inner)) = outer.get(1) else { panic!("DOT set arguments") };
    let Some(Value::List(items)) = inner.first() else { panic!("DOT set items") };
    Some(items)
}

fn pod_update(args: &[Value], target: i64, attacker: i64, weapon: i32, active: i64, payload: crate::services::effects::breacher::DotPayload) -> bool {
    let Some(items) = pod_items(args, target) else { return false };
    items.iter().any(|item| {
        let Value::Reduce { data, .. } = item else { panic!("DOT application") };
        let Value::Tuple(parts) = &**data else { panic!("DOT application envelope") };
        let Some(Value::Dict(state)) = parts.get(2) else { panic!("DOT application state") };
        let field = |name: &[u8]| state.iter().find(|(key, _)| key.as_bytes() == Some(name)).map(|(_, value)| value);
        field(b"_attackerID") == Some(&Value::Int(attacker))
            && field(b"_weaponTypeID") == Some(&Value::Int(i64::from(weapon)))
            && field(b"_targetID") == Some(&Value::Int(target))
            && field(b"_activityState") == Some(&Value::Int(active))
            && field(b"_maxDamage") == Some(&Value::Float(payload.max_damage_per_tick))
            && field(b"_maxHPNormalizedRatio") == Some(&Value::Float(payload.max_hp_fraction_per_tick))
    })
}

async fn flat_tick(receiver: &mut Receiver, attacker_ship: i64, launcher_type: i32, payload: crate::services::effects::breacher::DotPayload, phase: i64) {
    let (world, system, ship) = (receiver.client.world.clone(), receiver.system, receiver.ship);
    let (stats, resistance) = world.with(system, move |actor| {
        let stats = actor.combat_condition_snapshot(ship).expect("resident condition").single().expect("ordinary receiver").stats.clone();
        let resistance = actor.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, ATTR_BREACHER_POD_DAMAGE_RESISTANCE)).expect("resident fit");
        (stats, resistance.max(0.0))
    }).await.expect("actor");
    let total: f64 = stats.max.iter().sum();
    let expected = (payload.max_hp_fraction_per_tick * total).min(payload.max_damage_per_tick).trunc() * resistance;
    assert!(expected.is_finite() && expected > 0.0 && stats.max[0] > expected, "nonzero native flat tick and viable shield");
    let (_, rows, quality, dealt) = damage_commit(receiver, attacker_ship, launcher_type, phase).await;
    assert_eq!(quality, crate::services::effects::weapons::hit_quality(0.9), "native DOT report quality");
    assert!((dealt - expected).abs() <= expected.abs() * 1e-6 + 1e-8, "DOT amount follows captured pod, total HP and independent pod resistance");
    assert!(rows[0].0 > 0.0 && rows[0].1 > rows[0].0, "actual flat tick lands in shield without spill");
    assert!(((rows[0].1 - rows[0].0) - dealt).abs() <= dealt.abs() * 1e-6 + 1e-8, "flat report matches committed shield loss");
    assert_eq!(rows[1].0, rows[1].1, "shield-only DOT leaves armor unchanged");
    assert_eq!(rows[2].0, rows[2].1, "shield-only DOT leaves hull unchanged");
}

pub(super) async fn flat_consumer(scene: &mut panic::fixture::Scene, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, effect: i32, attrs: &[(i32, f64)]) {
    let mut source_attrs = attrs.to_vec();
    let buff = source_attrs.iter_mut().find(|(id, _)| *id == ATTR_BUFF_DURATION).expect("PANIC buff duration");
    buff.1 = 10_000.0;
    let source_index = panic::adopt_source(scene, db, sde, effect, &source_attrs).await;
    panic::fit_lock(scene.at(source_index), db).await;
    let center = panic::field_center(scene.at(source_index)).await;
    let source_ship = scene.at(source_index).fixture.ship;
    let scene_module = scene.at(source_index).module;
    let rocks = panic::grow(scene, db, source_ship, center, crate::space::asteroids::Field::Ore).await;
    let world = scene.world().expect("source world");
    let system = scene.system().expect("source system");
    let (rock, source_position) = outer_rock(&world, system, rocks).await;
    panic::prove_rock(scene.at(source_index), sde, rock).await;
    panic::lock_rock(scene.at(source_index), db, rock).await;
    panic::place_at(&world, system, source_ship, source_position).await;
    let source_owner = scene.at(source_index).fixture.character;
    assert!(crate::services::combat::targeting_charges::targets_of(source_owner).contains(&rock), "source retains its real ore lock");
    let selected = missiles::select(sde, missiles::Kind::Pod);
    let (launcher_type, pod_type, _, flag, _) = selected;
    let receiver_drone = ordinary_drone(sde, 650).expect("ordinary turret drone fitting receiver bay and bandwidth");
    let mut receiver = receiver_hull(scene, source_index, db, sde, 650, receiver_drone, None, &[], false).await;
    let (mut attacker, launcher) = missiles::arm(scene, source_index, db, sde, selected, None).await;
    let (world, system, victim, owner) = (receiver.client.world.clone(), receiver.system, receiver.ship, receiver.owner);
    let (attacker_ship, attacker_owner) = (attacker.ship, attacker.owner);
    assert!(!crate::services::fleets::same_fleet(attacker_owner, owner), "pod attacker is outside PANIC fleet");
    let source = scene.at(source_index);
    crate::services::drones::tests::resources::fleet::form_fleet(&mut source.client, source.system, source.fixture.character, source.fixture.ship, owner, victim).await.expect("receiver fleet");
    assert!(world.with(system, move |actor| actor.loaded_effective(attacker_ship, launcher))
        .await.expect("actor").is_some_and(|loaded| (loaded.1, loaded.2, loaded.3) == (pod_type, 1, false)), "one actual pod loaded");
    let module = crate::services::effects::lifecycle::Module { id: launcher, type_id: launcher_type, flag };
    let payload = world.with(system, move |actor| actor.with_combat_fit(attacker_ship, |fit, _, _|
        crate::services::effects::breacher::capture_dot(&fit.dogma, &module))).await.expect("actor").flatten().expect("captured loaded pod");
    assert!(payload.duration_ms > 20_000.0 && payload.duration_ms <= 300_000.0, "natural pod survives PANIC and has bounded expiry");
    let stats = shield_stats(&receiver).await;
    let resistance = world.with(system, move |actor| actor.with_combat_fit(victim, |fit, key, _| fit.dogma.value(key, ATTR_BREACHER_POD_DAMAGE_RESISTANCE))).await.expect("actor").expect("receiver fit").max(0.0);
    let tick = (payload.max_hp_fraction_per_tick * stats.max.iter().sum::<f64>()).min(payload.max_damage_per_tick).trunc() * resistance;
    let health = target_health(&receiver, victim).await;
    let remaining = health.0 + (stats.max[1] - health.1).max(0.0) + (stats.max[2] - health.2).max(0.0);
    assert!(tick.is_finite() && tick > 0.0 && remaining.is_finite()
        && tick * (payload.duration_ms / 1_000.0).ceil() < remaining, "complete natural DOT leaves positive total health");
    let (receiver_pos, attacker_pos) = world.with(system, move |actor| {
        use infinity_dogma::Key;
        let (velocity, lifetime, lock_range) = actor.with_combat_fit(attacker_ship, |fit, _, _| (
            fit.dogma.value(Key::Charge(launcher), ATTR_MAX_VELOCITY).max(1.0),
            fit.dogma.value(Key::Charge(launcher), ATTR_EXPLOSION_DELAY),
            fit.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE),
        )).expect("resident launcher fit");
        let source = actor.ball(source_ship).expect("source");
        let receiver = actor.ball(victim).expect("receiver");
        let attacker = actor.ball(attacker_ship).expect("attacker");
        assert!([velocity, lifetime, lock_range].iter().all(|v| v.is_finite() && *v > 0.0), "native pod flight and lock range");
        let gap = 1_000.0_f64.min(velocity * lifetime / 4_000.0).min(lock_range * 0.5);
        assert!(gap >= 100.0, "native pod reaches collision-clear target");
        let mut receiver_pos = source.position_at(actor.now_ms());
        receiver_pos[0] += f64::from(source.radius) + f64::from(receiver.radius) + 1_000.0;
        let mut attacker_pos = receiver_pos;
        attacker_pos[0] += f64::from(receiver.radius) + f64::from(attacker.radius) + gap;
        let points = [(source.position_at(actor.now_ms()), f64::from(source.radius)), (receiver_pos, f64::from(receiver.radius)), (attacker_pos, f64::from(attacker.radius))];
        assert!(points.iter().all(|&(point, radius)| clear_pose(actor, point, radius, &[source_ship, victim, attacker_ship])),
            "flat fixture positions clear all massive bodies");
        let panic_range = actor.resident_fit(source_ship, |fit, _| fit.dogma.value(Key::Module(scene_module), ATTR_MAX_RANGE)).expect("source fit");
        assert!(panic_range.is_finite() && 1_000.0 <= panic_range, "receiver remains in PANIC range");
        (receiver_pos, attacker_pos)
    }).await.expect("actor");
    panic::place_at(&world, system, victim, receiver_pos).await;
    panic::place_at(&world, system, attacker_ship, attacker_pos).await;
    missiles::lock(&mut attacker, victim).await;
    let (scene_tx, mut scene_rx) = tokio::sync::mpsc::unbounded_channel();
    world.observe(system, attacker_owner, attacker_ship, scene_tx).await.expect("attacker observer");
    let name = crate::services::effects::tests::fixture::effect_name(sde, EFFECT_USE_MISSILES);
    let phase = infinity_core::time::filetime_now();
    let activate = [Value::Int(launcher), Value::str(&name), Value::Int(victim), Value::Int(0)];
    crate::services::effects::tests::fixture::dogma_call(&mut attacker.client, "Activate", &activate).await.expect("public pod activation");
    let mut launches = Vec::new();
    for _ in 0..300 {
        launches = missiles::launches(&mut scene_rx, attacker_ship);
        if !launches.is_empty() { break; }
        assert!(world.after(system, 100).await, "actor stopped before pod launch");
    }
    assert_eq!(launches.len(), 1, "one paid native pod launch");
    assert_eq!(launches[0].1, victim, "pod launched at receiver");
    let loaded = world.with(system, move |actor| actor.loaded_effective(attacker_ship, launcher)).await.expect("actor").expect("consumed charge");
    assert_eq!((loaded.1, loaded.2), (pod_type, 0), "native launch consumes the loaded pod");
    let mut registered = false;
    let mut active = false;
    for _ in 0..300 {
        while let Ok((event, args)) = attacker.rx.try_recv() {
            if event == "OnDotVictimUpdated" {
                registered |= pod_update(&args, victim, attacker_owner, launcher_type, 1, payload);
                active |= pod_update(&args, victim, attacker_owner, launcher_type, 2, payload);
            }
        }
        if registered { break; }
        assert!(world.after(system, 100).await, "actor stopped before pod contact");
    }
    assert!(registered, "native pod contact registers the captured application");
    flat_tick(&mut receiver, attacker_ship, launcher_type, payload, phase).await;
    while let Ok((event, args)) = attacker.rx.try_recv() {
        if event == "OnDotVictimUpdated" {
            registered |= pod_update(&args, victim, attacker_owner, launcher_type, 1, payload);
            active |= pod_update(&args, victim, attacker_owner, launcher_type, 2, payload);
        }
    }
    assert!(registered && active, "real pod publishes registration and active tick");
    panic::accepted(scene.at(source_index), db, effect, "flat source").await;
    let (landed, landed_stats) = world.with(system, move |actor| (
        actor.runtime_collection_state(RuntimeReceiverKey::Ship(victim)).iter().any(|&(id, value, _)| id == 8 && value == -99.99),
        actor.combat_condition_snapshot(victim).expect("condition").single().expect("ordinary receiver").stats.clone(),
    )).await.expect("actor");
    let floor = infinity_config::game().combat.resonance_floor;
    assert!(landed && landed_stats.resonance[0].iter().all(|value| (*value - floor).abs() < 1e-9)
        && stats.resonance[0].iter().any(|value| *value > floor), "live PANIC lowers real shield resonance");
    let phase = infinity_core::time::filetime_now();
    flat_tick(&mut receiver, attacker_ship, launcher_type, payload, phase).await;
    assert!(world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(victim)).iter().any(|&(id, value, _)| id == 8 && value == -99.99)).await.expect("actor"), "PANIC remains live through flat tick");
    for _ in 0..300 {
        if world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(victim)).is_empty()).await.expect("actor") { break; }
        assert!(world.after(system, 100).await, "actor stopped before PANIC expiry");
    }
    assert!(world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(victim)).is_empty()).await.expect("actor"), "PANIC expired naturally");
    let restored = shield_stats(&receiver).await;
    assert_eq!(restored.resonance[0], stats.resonance[0], "native shield resonance restores");
    let phase = infinity_core::time::filetime_now();
    flat_tick(&mut receiver, attacker_ship, launcher_type, payload, phase).await;
    let mut cleared = false;
    for _ in 0..(payload.duration_ms as u64 / 100 + 100) {
        while let Ok((event, args)) = attacker.rx.try_recv() {
            if event == "OnDotVictimUpdated" && pod_items(&args, victim).is_some_and(|items| items.is_empty()) { cleared = true; }
        }
        if cleared { break; }
        assert!(world.after(system, 100).await, "actor stopped before DOT expiry");
    }
    assert!(cleared, "real DOT timer expires before scene cleanup");
    world.unobserve(attacker_owner);
}
