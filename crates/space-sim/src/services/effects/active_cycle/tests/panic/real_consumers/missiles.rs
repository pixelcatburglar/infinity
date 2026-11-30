use super::*;
use super::super as panic;
use infinity_core::consts::{CATEGORY_CHARGE, CATEGORY_MODULE, CATEGORY_SHIP, dogma::*};
use infinity_dogma::Key;

#[derive(Clone, Copy)]
pub(super) enum Kind { Pod, Ordinary }

fn charge_value(fit: &crate::services::fit::Fit, type_id: i32, attr: i32) -> f64 {
    fit.dogma.charge_value(0, type_id, attr, infinity_dogma::SourceScope::All)
}

fn flight_gap(velocity: f64, lifetime_ms: f64, lock_range: f64) -> Option<f64> {
    if ![velocity, lifetime_ms, lock_range].iter().all(|v| v.is_finite() && *v > 0.0) { return None; }
    let gap = (velocity * 8.0).min(lock_range * 0.5);
    (gap > 2_500.0 && gap >= velocity * 5.0 && lifetime_ms > gap / velocity * 1_000.0 + 1_000.0).then_some(gap)
}

pub(super) fn select(sde: &std::sync::Arc<infinity_sde::Sde>, kind: Kind) -> (i32, i32, i32, i32, i32) {
    let victim = sde.types.get(650).expect("receiver hull");
    let charge_fit = crate::services::fit::Fit::for_space_type(sde.clone(), 650, Vec::new());
    sde.types.iter().filter(|module| module.published == Some(true) && module.category_id == Some(CATEGORY_MODULE)
        && module.effects().iter().any(|row| row.effect_id == EFFECT_USE_MISSILES)).find_map(|module| {
        if module.group_id == Some(crate::services::effects::defenders::GROUP_MISSILE_LAUNCHER_DEFENDER)
            || !crate::services::effects::registry::activation_in_scope(sde, module.type_id, crate::services::effects::EffectKind::Missile) { return None; }
        let duration_attr = sde.dogma.effect(EFFECT_USE_MISSILES)?.duration_attribute_id?;
        let module_fit = crate::services::fit::Fit::for_space_type(sde.clone(), module.type_id, Vec::new());
        let duration = if matches!(kind, Kind::Pod) { module.attribute(duration_attr)? } else { module_fit.dogma.value(Key::Ship, duration_attr) };
        if !duration.is_finite() || duration <= 0.0 { return None; }
        if matches!(kind, Kind::Ordinary) && !module_fit.dogma.value(Key::Ship, ATTR_RELOAD_TIME).is_finite() { return None; }
        let list = module.attribute(ATTR_VALID_TARGET_WHITELIST).unwrap_or(0.0);
        if matches!(kind, Kind::Pod) && list <= 0.0 { return None; }
        if list > 0.0 && (list.fract() != 0.0 || !sde.typelists.contains(list as i64, 650, victim.group_id, victim.category_id)) { return None; }
        let (_, slots, flag) = crate::services::effects::fitting::rack(&sde.types, module.type_id)?;
        let charges = sde.types.iter().filter(|charge| {
            if charge.published != Some(true) || charge.category_id != Some(CATEGORY_CHARGE)
                || !crate::services::combat::targeting_charges::compatible_charge(sde, module.type_id, charge.type_id) { return false; }
            let dot = charge.effects().iter().any(|row| row.effect_id == EFFECT_DOT_MISSILE_LAUNCHING);
            match kind {
                Kind::Pod => dot && charge.attribute(ATTR_DOT_DURATION).is_some_and(|value| value > 20_000.0 && value <= 300_000.0)
                    && charge.attribute(ATTR_DOT_MAX_DAMAGE_PER_TICK).is_some_and(|value| value.is_finite() && value > 0.0)
                    && charge.attribute(ATTR_DOT_MAX_HP_PERCENTAGE_PER_TICK).is_some_and(|value| value.is_finite() && value > 0.0),
                Kind::Ordinary => {
                    let value = |attr| charge_value(&charge_fit, charge.type_id, attr);
                    !dot && charge.group_id != Some(crate::services::effects::defenders::GROUP_DEFENDER_MISSILE)
                        && [ATTR_MAX_VELOCITY, ATTR_EXPLOSION_DELAY, ATTR_AOE_CLOUD_SIZE, ATTR_AOE_VELOCITY, ATTR_AOE_DAMAGE_REDUCTION_FACTOR].iter()
                            .all(|&attr| { let v = value(attr); v.is_finite() && v > 0.0 })
                        && value(ATTR_MAX_VELOCITY) >= 500.0
                        && crate::services::combat::ATTR_DAMAGE.iter().any(|&attr| { let v = value(attr); v.is_finite() && v > 0.0 })
                },
            }
        });
        let groups: Vec<i32> = (1..).map_while(|index| sde.dogma.attributes_by_name(&format!("canFitShipGroup{index:02}")).next())
            .filter_map(|attr| module.attribute(attr.attribute_id)).filter(|value| *value > 0.0).map(|value| value as i32).collect();
        let types: Vec<i32> = (1..).map_while(|index| sde.dogma.attributes_by_name(&format!("canFitShipType{index}")).next())
            .filter_map(|attr| module.attribute(attr.attribute_id)).filter(|value| *value > 0.0).map(|value| value as i32).collect();
        charges.take(if matches!(kind, Kind::Pod) { 1 } else { usize::MAX }).find_map(|charge| {
        let (hull, drone) = sde.types.iter().filter(|hull| hull.published == Some(true) && hull.category_id == Some(CATEGORY_SHIP)
            && (groups.is_empty() && types.is_empty() || groups.contains(&hull.group_id.unwrap_or(0)) || types.contains(&hull.type_id))
            && hull.fit_attribute(slots).unwrap_or(0.0) >= 1.0
            && (!module.effects().iter().any(|effect| effect.effect_id == EFFECT_LAUNCHER_FITTED)
                || hull.fit_attribute(ATTR_LAUNCHER_SLOTS_LEFT).is_some_and(|slots| slots >= 1.0))
            && module.attribute(ATTR_CPU).unwrap_or(0.0) <= hull.fit_attribute(ATTR_CPU_OUTPUT).unwrap_or(0.0)
            && module.attribute(ATTR_POWER).unwrap_or(0.0) <= hull.fit_attribute(ATTR_POWER_OUTPUT).unwrap_or(0.0)
            && (matches!(kind, Kind::Pod) || hull.fit_attribute(ATTR_MAX_TARGET_RANGE).is_some_and(|range|
                flight_gap(charge_value(&charge_fit, charge.type_id, ATTR_MAX_VELOCITY),
                    charge_value(&charge_fit, charge.type_id, ATTR_EXPLOSION_DELAY), range).is_some())))
            .find_map(|hull| ordinary_drone(sde, hull.type_id).map(|drone| (hull.type_id, drone)))?;
        Some((module.type_id, charge.type_id, hull, flag, drone))
        })
    }).expect("published compatible launcher, charge and hull")
}

pub(super) async fn arm(scene: &mut panic::fixture::Scene, source_index: usize, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, selected: (i32, i32, i32, i32, i32), alternate: Option<i32>) -> (Receiver, i64) {
    let (launcher_type, charge_type, hull, flag, drone) = selected;
    let mut charges = vec![charge_type];
    if let Some(alternate) = alternate { charges.push(alternate); }
    let calibration = alternate.map(|_| {
        let duration = sde.dogma.effect(EFFECT_USE_MISSILES).and_then(|row| row.duration_attribute_id).expect("launcher duration attribute");
        let fit = crate::services::fit::Fit::for_space_type(sde.clone(), launcher_type, Vec::new());
        let native_duration = fit.dogma.value(Key::Ship, duration);
        let native_reload = fit.dogma.value(Key::Ship, ATTR_RELOAD_TIME);
        assert!(native_duration.is_finite() && native_duration > 0.0, "launcher has native duration");
        assert!(native_reload.is_finite(), "launcher has native reload value");
        [(duration, 30_000.0), (ATTR_RELOAD_TIME, 1_000.0)]
    });
    let attrs = calibration.as_ref().map_or(&[][..], |attrs| &attrs[..]);
    let mut attacker = receiver_hull(scene, source_index, db, sde, hull, drone, Some((launcher_type, flag, attrs)), &charges, false).await;
    let (world, system, owner, ship) = (attacker.client.world.clone(), attacker.system, attacker.owner, attacker.ship);
    let mut trained = vec![hull, launcher_type, charge_type];
    if let Some(alternate) = alternate { trained.push(alternate); }
    let required = required_skills_for(sde, &trained);
    crate::services::skills::gm::apply(&mut attacker.client, owner, infinity_social::skills::gm::Change::Set(required)).await.expect("launcher skills");
    crate::services::effects::tests::fixture::publish_fit(db, &world, system, owner, ship).await;
    let module = attacker.module.expect("fitted launcher");
    let mut fit = crate::services::fit::Fit::load(db, sde.clone(), owner, ship).await.expect("load launcher fit");
    let modules = infinity_storage::dao::items::fit::modules(db, ship).await.expect("load launcher modules");
    crate::services::effects::fitting::validate_fit_loaded(&fit, sde, &modules, module).expect("launcher fits hull and skills");
    crate::services::effects::fitting::validate_online_loaded(&mut fit, sde, &modules, module).expect("launcher fits power and CPU");
    let cargo = attacker.cargo[0];
    reload(&mut attacker, module, cargo, charge_type).await;
    (attacker, module)
}

async fn reload(attacker: &mut Receiver, module: i64, cargo: i64, charge_type: i32) {
    let (world, system, ship) = (attacker.client.world.clone(), attacker.system, attacker.ship);
    crate::services::combat::targeting_charges::load_ammo_core(&mut attacker.client, ship, vec![module], vec![cargo], Some(ship)).await.expect("load actual missile");
    let marker = { crate::services::combat::state().reloading.get(&module).copied() };
    if let Some(marker) = marker {
        let deadline = infinity_core::time::unix_ms_from_filetime_ceil(marker);
        let now = world.with(system, |actor| actor.now_ms()).await.expect("reload actor");
        let delay = u64::try_from(deadline.saturating_sub(now).max(0)).expect("reload delay");
        assert!(world.after(system, delay).await, "actor stopped before reload deadline");
        crate::services::combat::targeting_charges::tests::wait_marker(module, marker).await;
    }
    let loaded = world.with(system, move |actor| actor.loaded_effective(ship, module)).await.expect("actor").expect("loaded charge");
    assert_eq!((loaded.1, loaded.2, loaded.3), (charge_type, 1, false), "one actual missile loaded");
}

pub(super) async fn lock(attacker: &mut Receiver, victim: i64) {
    let args = [Value::Int(victim)];
    crate::services::effects::tests::fixture::dogma_call(&mut attacker.client, "AddTarget", &args).await.expect("public target admission");
    for _ in 0..300 {
        if crate::services::combat::targeting_charges::targets_of(attacker.owner).contains(&victim) { break; }
        assert!(attacker.client.world.after(attacker.system, 100).await, "actor stopped during target lock");
    }
    assert!(crate::services::combat::targeting_charges::targets_of(attacker.owner).contains(&victim), "real missile target locked");
}

fn payload(fit: &crate::services::fit::Fit, module: i64) -> ([f64; 4], f64, f64, f64) {
    let multiplier = fit.dogma.value(Key::Char, ATTR_MISSILE_DAMAGE_MULTIPLIER).max(0.0);
    (crate::services::combat::ATTR_DAMAGE.map(|id| fit.dogma.value(Key::Charge(module), id) * multiplier),
        fit.dogma.value(Key::Charge(module), ATTR_AOE_CLOUD_SIZE),
        fit.dogma.value(Key::Charge(module), ATTR_AOE_VELOCITY),
        fit.dogma.value(Key::Charge(module), ATTR_AOE_DAMAGE_REDUCTION_FACTOR))
}

pub(super) fn launches(rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>, ship: i64) -> Vec<(i64, i64)> {
    let mut launches = Vec::new();
    while let Ok(delivery) = rx.try_recv() {
        if matches!(&delivery, crate::space::SceneDelivery::Notify { event: "OnFleetStateChange", .. }) { continue; }
        for event in crate::space::system::tests::events::destiny(delivery) {
            let Value::Tuple(envelope) = event else { continue };
            let Some(Value::Tuple(call)) = envelope.get(1) else { continue };
            if call.first() != Some(&Value::str("LaunchMissile")) { continue; }
            let Some(Value::Tuple(args)) = call.get(1) else { panic!("launch args") };
            if args.get(2) != Some(&Value::Int(ship)) { continue; }
            assert_eq!(args.len(), 5, "native launch event shape");
            launches.push((args[0].as_int().expect("missile id"), args[1].as_int().expect("target id")));
        }
    }
    launches
}

pub(super) async fn frozen_consumer(scene: &mut panic::fixture::Scene, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>) {
    use std::sync::atomic::Ordering;
    let selected = select(sde, Kind::Ordinary);
    let (launcher_type, charge_type, _, _, _) = selected;
    let receiver_drone = ordinary_drone(sde, 650).expect("ordinary turret drone fitting receiver bay and bandwidth");
    let mut receiver = receiver_hull(scene, 0, db, sde, 650, receiver_drone, None, &[], false).await;
    let victim_ball = receiver.client.world.ball(receiver.system, receiver.ship).await.expect("receiver");
    let signature = crate::services::effects::weapons::target_signature(sde, &victim_ball);
    let baseline_stats = shield_stats(&receiver).await;
    let charge_fit = crate::services::fit::Fit::for_space_type(sde.clone(), 650, Vec::new());
    let score = |ty: &infinity_sde::types::TypeData| -> Option<f64> {
        let cloud = charge_value(&charge_fit, ty.type_id, ATTR_AOE_CLOUD_SIZE);
        let velocity = charge_value(&charge_fit, ty.type_id, ATTR_AOE_VELOCITY);
        let drf = charge_value(&charge_fit, ty.type_id, ATTR_AOE_DAMAGE_REDUCTION_FACTOR);
        if ![cloud, velocity, drf].iter().all(|value| value.is_finite() && *value > 0.0) { return None; }
        let factor = crate::services::effects::weapons::missile_applied(signature, 0.0, cloud, velocity, drf);
        Some(crate::services::combat::ATTR_DAMAGE.iter().zip(baseline_stats.resonance[0])
            .map(|(&attr, resonance)| charge_value(&charge_fit, ty.type_id, attr) * factor * resonance).sum())
    };
    let first_score = score(sde.types.get(charge_type).expect("first missile")).expect("first missile damage");
    let alternate = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_CHARGE)
        && ty.type_id != charge_type && ty.group_id != Some(crate::services::effects::defenders::GROUP_DEFENDER_MISSILE)
        && !ty.effects().iter().any(|row| row.effect_id == EFFECT_DOT_MISSILE_LAUNCHING)
        && crate::services::combat::targeting_charges::compatible_charge(sde, launcher_type, ty.type_id)
        && score(ty).is_some_and(|value| value.is_finite() && value > 0.0 && (value - first_score).abs() > first_score.abs() * 0.01 + 1e-8))
        .expect("compatible alternate missile with distinguishable fitted damage").type_id;
    let (mut attacker, launcher) = arm(scene, 0, db, sde, selected, Some(alternate)).await;
    let (world, system, victim, owner) = (receiver.client.world.clone(), receiver.system, receiver.ship, receiver.owner);
    let (ship, attacker_owner) = (attacker.ship, attacker.owner);
    assert!(world.with(system, move |actor| actor.runtime_collection_state(infinity_dogma::runtime::RuntimeReceiverKey::Ship(ship)).is_empty()
        && actor.runtime_collection_state(infinity_dogma::runtime::RuntimeReceiverKey::Ship(victim)).is_empty()).await.expect("actor"),
        "general public-stop case has no PANIC receiver state");
    let ((raw, cloud, aoe_velocity, drf), velocity, lifetime, lock_range) = world.with(system, move |actor| {
        actor.with_combat_fit(ship, |fit, _, _| (
            payload(fit, launcher),
            fit.dogma.value(Key::Charge(launcher), ATTR_MAX_VELOCITY).max(1.0),
            fit.dogma.value(Key::Charge(launcher), ATTR_EXPLOSION_DELAY),
            fit.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE),
        ))
    }).await.expect("actor").expect("resident launcher fit");
    assert!(raw.iter().all(|value| value.is_finite() && *value >= 0.0) && raw.iter().any(|value| *value > 0.0)
        && [cloud, aoe_velocity, drf, velocity, lifetime, lock_range].iter().all(|value| value.is_finite() && *value > 0.0), "real fitted ordinary missile payload");
    let source = world.ball(system, scene.at(0).fixture.ship).await.expect("scene source");
    let mut target_pos = source.pos;
    target_pos[0] += 5_000.0;
    panic::place_at(&world, system, victim, target_pos).await;
    let mut launch_pos = target_pos;
    let gap = flight_gap(velocity, lifetime, lock_range).expect("real target range and flight leave a reload window");
    launch_pos[0] += gap;
    assert!(world.with(system, move |actor| {
        let target = actor.ball(victim).expect("receiver");
        let attacker = actor.ball(ship).expect("attacker");
        clear_pose(actor, target_pos, f64::from(target.radius), &[victim, ship])
            && clear_pose(actor, launch_pos, f64::from(attacker.radius), &[victim, ship])
            && gap > f64::from(target.radius) + f64::from(attacker.radius)
    }).await.expect("actor"), "frozen missile launch and target positions clear massive bodies");
    panic::place_at(&world, system, ship, launch_pos).await;
    let (signature, stats, initial_health) = world.with(system, move |actor| {
        let target = actor.ball(victim).expect("receiver");
        assert!(target.vel == [0.0; 3] && target.mode != crate::space::MODE_WARP, "stationary target for native missile application");
        let signature = crate::services::effects::weapons::target_signature(actor.sde().expect("sde"), target);
        let stats = actor.combat_condition_snapshot(victim).expect("condition").single().expect("ordinary receiver").stats.clone();
        let health = actor.ship_condition(victim).expect("health");
        (signature, stats, health)
    }).await.expect("actor");
    let factor = crate::services::effects::weapons::missile_applied(signature, 0.0, cloud, aoe_velocity, drf);
    let expected: f64 = raw.iter().zip(stats.resonance[0]).map(|(amount, resonance)| amount * factor * resonance).sum();
    assert!(expected.is_finite() && expected > 0.0 && expected < initial_health.0 * 0.5, "ordinary missile has positive nonlethal shield damage");
    lock(&mut attacker, victim).await;
    let (scene_tx, mut scene_rx) = tokio::sync::mpsc::unbounded_channel();
    world.observe(system, attacker_owner, ship, scene_tx).await.expect("attacker observer");
    let name = crate::services::effects::tests::fixture::effect_name(sde, EFFECT_USE_MISSILES);
    let phase = infinity_core::time::filetime_now();
    let activate = [Value::Int(launcher), Value::str(&name), Value::Int(victim), Value::Int(100)];
    crate::services::effects::tests::fixture::dogma_call(&mut attacker.client, "Activate", &activate).await.expect("public missile activation");
    let mut flight = None;
    for _ in 0..200 {
        flight = world.with(system, move |actor| {
            let mut matching = actor.balls().filter(|ball| ball.type_id == charge_type && ball.mode == crate::space::MODE_MISSILE
                && actor.projectile_damageable(ball.id)
                && ball.slim.iter().any(|(key, value)| *key == "sourceShipID" && value.as_int() == Some(ship))
                && ball.slim.iter().any(|(key, value)| *key == "launchModules" && value.items().is_some_and(|items| items.iter().any(|item| item.as_int() == Some(launcher)))));
            let found = matching.next().map(|ball| (ball.id, ball.max_vel, actor.now_ms()));
            assert!(matching.next().is_none(), "one native projectile");
            found
        }).await.expect("actor");
        if flight.is_some() { break; }
        assert!(world.after(system, 100).await, "actor stopped before missile flight");
    }
    let (flight, speed, observed_at) = flight.expect("paid native projectile entered flight");
    assert_eq!(speed, velocity as f32, "flight carries captured missile velocity");
    let paid = world.with(system, move |actor| actor.loaded_effective(ship, launcher)).await.expect("actor").expect("loaded slot");
    assert_eq!((paid.1, paid.2), (charge_type, 0), "first native launch paid exactly one charge");
    let generation = crate::services::combat::state().active.get(&launcher).map(|active| active.stop.clone()).expect("live launcher activation");
    assert!(!generation.load(Ordering::Relaxed), "source activation remains open before stop");
    let deactivate = [Value::Int(launcher), Value::str(&name)];
    crate::services::effects::tests::fixture::dogma_call(&mut attacker.client, "Deactivate", &deactivate).await.expect("public launcher stop");
    assert!(generation.load(Ordering::Relaxed), "public stop closes the original activation generation");
    assert!(world.with(system, move |actor| actor.ball(flight).is_some_and(|ball| ball.mode == crate::space::MODE_MISSILE)
        && actor.projectile_damageable(flight) && actor.pilot_ball(attacker_owner).is_some_and(|ball| ball.id == ship)
        && actor.pilot_ball(owner).is_some_and(|ball| ball.id == victim)).await.expect("actor"), "original projectile and both pilots survive source stop");
    let alternate_cargo = attacker.cargo[1];
    reload(&mut attacker, launcher, alternate_cargo, alternate).await;
    let now = world.with(system, |actor| actor.now_ms()).await.expect("actor");
    let remaining = u64::try_from(observed_at.saturating_add(5_000).saturating_sub(now).max(0)).expect("flight wait");
    assert!(world.after(system, remaining).await, "actor stopped during five-second flight");
    let (other_raw, other_cloud, other_velocity, other_drf, flight_live, target_still) = world.with(system, move |actor| {
        let inputs = actor.with_combat_fit(ship, |fit, _, _| payload(fit, launcher)).expect("reloaded resident fit");
        let flight_live = actor.ball(flight).is_some_and(|ball| ball.mode == crate::space::MODE_MISSILE) && actor.projectile_damageable(flight);
        let target_still = actor.ball(victim).is_some_and(|ball| ball.vel == [0.0; 3]);
        (inputs.0, inputs.1, inputs.2, inputs.3, flight_live, target_still)
    }).await.expect("actor");
    let other_factor = crate::services::effects::weapons::missile_applied(signature, 0.0, other_cloud, other_velocity, other_drf);
    let other_expected: f64 = other_raw.iter().zip(stats.resonance[0]).map(|(amount, resonance)| amount * other_factor * resonance).sum();
    assert!(flight_live && target_still && other_expected.is_finite() && other_expected > 0.0
        && (other_expected - expected).abs() > expected.abs() * 0.01 + 1e-8, "same A flight survives real B reload and B has distinguishable fitted damage");
    let (_, rows, quality, dealt) = damage_commit(&mut receiver, ship, launcher_type, phase).await;
    assert_eq!(quality, crate::services::effects::weapons::hit_quality(0.9), "native missile report quality");
    assert!((dealt - expected).abs() <= expected.abs() * 1e-6 + 1e-8, "post-stop native impact matches the fitted launch payload");
    assert!((dealt - other_expected).abs() > expected.abs() * 0.005 + 1e-8, "impact does not use the reloaded B payload");
    assert!(rows[0].0 > 0.0 && ((rows[0].1 - rows[0].0) - dealt).abs() <= dealt.abs() * 1e-6 + 1e-8, "original flight commits shield damage");
    assert_eq!([rows[1], rows[2]], [(initial_health.1, initial_health.1), (initial_health.2, initial_health.2)], "ordinary missile did not penetrate armor or hull");
    assert!(world.with(system, move |actor| actor.ball(flight).is_none()
        && actor.pilot_ball(attacker_owner).is_some_and(|ball| ball.id == ship)
        && actor.pilot_ball(owner).is_some_and(|ball| ball.id == victim)).await.expect("actor"), "original flight completed with both pilots live");
    assert!(world.after(system, 2_000).await, "actor stopped after missile terminal");
    while let Ok((event, args)) = receiver.rx.try_recv() {
        if event != "OnDamageMessage" { continue; }
        let [payload] = args.as_slice() else { panic!("damage message shape") };
        assert!(!(infinity_service::values::value_field(payload, "source") == Some(&Value::Int(ship))
            && infinity_service::values::value_field(payload, "weapon") == Some(&Value::Int(i64::from(launcher_type)))), "original missile has only one terminal report");
    }
    let paid_after = world.with(system, move |actor| actor.loaded_effective(ship, launcher)).await.expect("actor").expect("loaded slot");
    assert_eq!((paid_after.1, paid_after.2), (alternate, 1), "alternate remains loaded and was not fired");
    let (ack, receipt) = tokio::sync::oneshot::channel();
    world.with(system, move |actor| actor.queue_destiny_flush(ack)).await.expect("actor");
    receipt.await.expect("missile event prefix");
    assert_eq!(launches(&mut scene_rx, ship), vec![(flight, victim)], "one original projectile launch and no successor");
    world.unobserve(attacker_owner);
}
