use super::*;
use super::super as panic;

fn assert_custom_notify(result: &Result<Value, infinity_service::call::CallError>, expected: &str, label: &str) {
    assert!(matches!(result, Err(infinity_service::call::CallError::User { msg, dict })
        if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY
            && *dict == vec![("notify".into(), Value::unicode(expected))]), "{label}: {result:?}");
}

pub(super) async fn cloak_and_warp_consumer(scene: &mut panic::fixture::Scene, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, effect: i32, attrs: &[(i32, f64)]) {
    use crate::services::fit::{Fit};
    use infinity_dogma::{Key, runtime::RuntimeReceiverKey};
    use infinity_core::consts::{CATEGORY_MODULE, dogma::*};
    let source_index = panic::adopt_source(scene, db, sde, effect, attrs).await;
    panic::fit_lock(scene.at(source_index), db).await;
    let center = panic::field_center(scene.at(source_index)).await;
    let source_ship = scene.at(source_index).fixture.ship;
    let rocks = panic::grow(scene, db, source_ship, center, crate::space::asteroids::Field::Ore).await;
    let world = scene.world().expect("source world");
    let system = scene.system().expect("source system");
    let (rock, source_position) = outer_rock(&world, system, rocks).await;
    panic::prove_rock(scene.at(source_index), sde, rock).await;
    panic::lock_rock(scene.at(source_index), db, rock).await;
    panic::place_at(&world, system, source_ship, source_position).await;
    let source_owner = scene.at(source_index).fixture.character;
    assert!(crate::services::combat::targeting_charges::targets_of(source_owner).contains(&rock), "source retains its real ore lock");
    let hull = sde.types.get(650).expect("receiver hull");
    let (cloak_type, cloak_effect, flag) = sde.types.iter().filter(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)).find_map(|ty| {
        let (_, slots, flag) = crate::services::effects::fitting::rack(&sde.types, ty.type_id)?;
        if hull.fit_attribute(slots).unwrap_or(0.0) < 1.0
            || ty.attribute(ATTR_CPU).unwrap_or(0.0) > hull.fit_attribute(ATTR_CPU_OUTPUT).unwrap_or(0.0)
            || ty.attribute(ATTR_POWER).unwrap_or(0.0) > hull.fit_attribute(ATTR_POWER_OUTPUT).unwrap_or(0.0) { return None; }
        [EFFECT_CLOAKING, EFFECT_CLOAKING_PROTOTYPE, EFFECT_CLOAKING_WARP_SAFE].into_iter().find_map(|id| {
            if !ty.effects().iter().any(|row| row.effect_id == id) { return None; }
            let resolved = crate::services::effects::registry::resolve(sde, id)?;
            let cooldown = ty.attribute(ATTR_REACTIVATION_DELAY)?;
            (cooldown.is_finite() && (0.0..=120_000.0).contains(&cooldown)
                && resolved.manually_activatable()).then_some((ty.type_id, id, flag))
        })
    }).expect("published cloak with compatible rack and bounded cooldown");
    let drone_type = ordinary_drone(sde, 650).expect("ordinary turret drone fitting receiver bay and bandwidth");
    let mut receiver = receiver_hull(scene, source_index, db, sde, 650, drone_type, Some((cloak_type, flag, &[])), &[], true).await;
    let module = receiver.module.expect("fitted cloak");
    let panic_module = scene.at(source_index).module;
    let (world, system, ship, owner) = (receiver.client.world.clone(), receiver.system, receiver.ship, receiver.owner);
    let (scene_tx, _scene_rx) = tokio::sync::mpsc::unbounded_channel();
    world.observe(system, owner, ship, scene_tx).await.expect("receiver scene");
    let source = scene.at(source_index);
    crate::services::drones::tests::resources::fleet::form_fleet(&mut source.client, source.system, source.fixture.character, source.fixture.ship, owner, ship).await.expect("receiver fleet");
    let required = required_skills_for(sde, &[650, cloak_type]);
    crate::services::skills::gm::apply(&mut receiver.client, owner, infinity_social::skills::gm::Change::Set(required)).await.expect("cloak required skills");
    crate::services::effects::tests::fixture::publish_fit(db, &world, system, owner, ship).await;
    let source = world.ball(system, source_ship).await.expect("source");
    let receiver_ball = world.ball(system, ship).await.expect("receiver");
    let mut position = source.pos;
    position[0] += f64::from(source.radius) + f64::from(receiver_ball.radius) + 3_000.0;
    panic::place_at(&world, system, ship, position).await;
    assert!(crate::services::combat::targeting_charges::targeters_of(ship).is_empty(), "receiver is not targeted");
    let ready = world.with(system, move |actor| {
        actor.pilot_ball(owner).is_some_and(|ball| ball.id == ship)
            && actor.ball(ship).is_some_and(|ball| ball.cloak == 0)
            && !actor.has_module_cloak(ship) && !actor.cloak_obstructed(ship)
            && actor.cloak_reactivation_ready(module)
            && actor.ball(source_ship).zip(actor.ball(ship)).is_some_and(|(source, receiver)| {
                let gap = crate::space::dist(source.position_at(actor.now_ms()), receiver.position_at(actor.now_ms()))
                    - f64::from(source.radius) - f64::from(receiver.radius);
                actor.resident_fit(source_ship, |fit, _| fit.dogma.value(Key::Module(panic_module), ATTR_MAX_RANGE))
                    .is_some_and(|range| range.is_finite() && gap <= range)
            })
            && !crate::space::sovereignty::links::blocks(actor, ship)
    }).await.expect("actor");
    assert!(ready, "passive receiver satisfies native cloak geometry and actor gates");
    let name = crate::services::effects::tests::fixture::effect_name(sde, cloak_effect);
    let activate = [Value::Int(module), Value::str(&name), Value::None, Value::Int(100)];
    let deactivate = [Value::Int(module), Value::str(&name)];
    let fit = Fit::load_in_space(db, &world, system, owner, ship).await.expect("receiver fit");
    assert!(fit.dogma.value(Key::Ship, 1163) > 0.0 && fit.dogma.value(Key::Ship, 2454) <= 0.0, "native baseline permits cloak");
    let cooldown = fit.dogma.value(Key::Module(module), ATTR_REACTIVATION_DELAY);
    assert!(cooldown.is_finite() && (0.0..=120_000.0).contains(&cooldown), "fitted cloak cooldown stays bounded");
    crate::services::effects::tests::fixture::dogma_call(&mut receiver.client, "Activate", &activate).await.expect("baseline public cloak");
    let mut cloaked = false;
    for _ in 0..300 {
        if world.ball(system, ship).await.expect("receiver").cloak != 0 { cloaked = true; break; }
        assert!(world.after(system, 100).await, "actor stopped before baseline cloak");
    }
    assert!(cloaked, "baseline cloak reaches the actor");
    crate::services::effects::tests::fixture::dogma_call(&mut receiver.client, "Deactivate", &deactivate).await.expect("baseline public deactivate");
    let mut restored = false;
    for _ in 0..1800 {
        if world.with(system, move |actor| actor.ball(ship).is_some_and(|ball| ball.cloak == 0)
            && !actor.has_module_cloak(ship) && actor.cloak_reactivation_ready(module)).await.expect("actor") { restored = true; break; }
        assert!(world.after(system, 100).await, "actor stopped before baseline cloak recovery");
    }
    assert!(restored, "baseline cloak deactivates and its real cooldown expires");
    let baseline_warp = fit.dogma.value(Key::Ship, ATTR_WARP_SCRAMBLE_STATUS);
    let warp_need = fit.dogma.value(Key::Ship, ATTR_WARP_CAPACITOR_NEED);
    let cap = crate::services::combat::groups_health::capacitor_snapshot(db, &world, system, ship).await.expect("capacitor snapshot").expect("receiver capacitor");
    assert!(baseline_warp <= 0.0 && warp_need.is_finite() && warp_need >= 0.0 && cap.level.is_finite() && cap.level > 0.0, "baseline warp and capacitor are available");
    let map = sde.clone();
    let (warp_ready, destination) = world.with(system, move |actor| {
        let Some(ball) = actor.ball(ship) else { return (false, None) };
        let ready = ball.free && ball.cloak == 0 && ball.mode != crate::space::MODE_WARP
            && actor.pilot_ball(owner).is_some_and(|pilot| pilot.id == ship)
            && !actor.interdicted(ship) && !crate::space::sovereignty::links::blocks(actor, ship)
            && !crate::services::effects::active_cycle::mode_locked(actor, ship)
            && actor.super_weapon_immobile_until(ship).is_none_or(|until| until <= actor.now_ms());
        if !ready { return (false, None); }
        let destination = actor.balls().filter_map(|target| {
            let celestial = map.map.celestial(target.id)?;
            if celestial.group_id == Some(i64::from(infinity_core::consts::GROUP_ASTEROID_BELT))
                || !actor.visible_to(owner, target.id) { return None; }
            let warp_in = actor.warp_in(target.id);
            let point = warp_in.unwrap_or_else(|| target.position_at(actor.now_ms()));
            let clearance = if warp_in.is_some() { 0.0 } else { f64::from(target.radius) + f64::from(ball.radius) + 2_500.0 };
            let distance = crate::space::dist(ball.position_at(actor.now_ms()), point);
            let cost = warp_need * ball.mass * distance / infinity_core::consts::AU;
            (distance.is_finite() && clearance.is_finite() && distance - clearance > 200_000.0
                && cost.is_finite() && cost <= cap.level * 0.3).then_some((target.id, point, clearance, distance))
        }).min_by(|left, right| left.3.total_cmp(&right.3));
        (ready, destination)
    }).await.expect("actor");
    assert!(warp_ready, "baseline warp actor gates");
    let (destination, point, clearance, distance) = destination.expect("visible non-belt celestial beyond minimum warp distance within native capacitor");
    let warp_args = [Value::str("item"), Value::Int(destination)];
    let warp_kwargs = Value::None;
    let warp_call = Call { request: None, service: "beyonce", method: "CmdWarpToStuff", args: &warp_args, kwargs: &warp_kwargs, bound: false, bind_params: None };
    assert_eq!(receiver.client.session.int("charid"), Some(owner));
    assert_eq!(receiver.client.session.int("shipid"), Some(ship));
    assert_eq!(receiver.client.session.int("solarsystemid"), Some(system));
    assert!(distance > 200_000.0, "native warp destination is not an approach");
    panic::accepted(scene.at(source_index), db, effect, "cloak source").await;
    let (landed, blocked, legal) = world.with(system, move |actor| {
        let landed = actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 5 && value == 1.0);
        let (blocked, can_cloak, mode) = actor.with_combat_fit(ship, |fit, key, _| (
            fit.dogma.value(key, 2454), fit.dogma.value(key, 1163),
            crate::services::effects::active_cycle::early_deactivation_locked(&fit.dogma, owner, module),
        )).expect("receiver fit");
        let legal = actor.pilot_ball(owner).is_some_and(|ball| ball.id == ship)
            && actor.ball(ship).is_some_and(|ball| ball.cloak == 0)
            && !actor.has_module_cloak(ship) && !actor.cloak_obstructed(ship) && can_cloak > 0.0 && !mode
            && actor.cloak_reactivation_ready(module) && !crate::space::sovereignty::links::blocks(actor, ship);
        (landed, blocked, legal)
    }).await.expect("actor");
    assert!(landed && blocked > 0.0 && legal && crate::services::combat::targeting_charges::targeters_of(ship).is_empty(), "live PANIC is the restriction on an otherwise legal cloak");
    let refusal = crate::services::effects::tests::fixture::dogma_call(&mut receiver.client, "Activate", &activate).await;
    assert_custom_notify(&refusal, infinity_core::messages::effects::CLOAK_UNSUITABLE, "live PANIC refuses cloak");
    assert_eq!(world.ball(system, ship).await.expect("receiver").cloak, 0, "refused cloak remains visible");
    let live_cap = crate::services::combat::groups_health::capacitor_snapshot(db, &world, system, ship).await.expect("capacitor snapshot").expect("receiver capacitor");
    let (warp_landed, warp_blocked, warp_legal) = world.with(system, move |actor| {
        let warp_landed = actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 4 && value == 100.0);
        let (warp_blocked, live_warp_need) = actor.with_combat_fit(ship, |fit, key, _| (
            fit.dogma.value(key, ATTR_WARP_SCRAMBLE_STATUS), fit.dogma.value(key, ATTR_WARP_CAPACITOR_NEED),
        )).expect("receiver fit");
        let ball = actor.ball(ship).expect("receiver");
        let cost = live_warp_need * ball.mass * crate::space::dist(ball.position_at(actor.now_ms()), point) / infinity_core::consts::AU;
        let warp_legal = actor.pilot_ball(owner).is_some_and(|pilot| pilot.id == ship)
            && ball.free && ball.cloak == 0 && ball.mode != crate::space::MODE_WARP
            && actor.visible_to(owner, destination) && !actor.interdicted(ship)
            && !crate::space::sovereignty::links::blocks(actor, ship)
            && !crate::services::effects::active_cycle::mode_locked(actor, ship)
            && actor.super_weapon_immobile_until(ship).is_none_or(|until| until <= actor.now_ms())
            && live_warp_need.is_finite() && live_warp_need >= 0.0 && ball.mass.is_finite() && ball.mass >= 0.0
            && live_cap.level.is_finite() && cost.is_finite() && cost >= 0.0 && cost <= live_cap.level * 0.8;
        (warp_landed, warp_blocked, warp_legal)
    }).await.expect("actor");
    assert!(warp_landed && warp_blocked > 0.0 && warp_legal, "live PANIC is the only warp restriction");
    let refusal = crate::services::ship::dispatch(&mut receiver.client, &warp_call).await.expect("warp dispatch");
    assert_custom_notify(&refusal, infinity_core::messages::effects::WARP_SCRAMBLED, "live PANIC refuses public warp");
    assert!(world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 4 && value == 100.0)
        && actor.ball(ship).is_some_and(|ball| ball.mode != crate::space::MODE_WARP)).await.expect("actor"), "refused warp leaves live PANIC receiver in place");
    for _ in 0..1000 {
        if world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).is_empty()).await.expect("actor") { break; }
        assert!(world.after(system, 100).await, "actor stopped before PANIC expiry");
    }
    let expired = Fit::load_in_space(db, &world, system, owner, ship).await.expect("receiver fit");
    assert_eq!(expired.dogma.value(Key::Ship, 2454), fit.dogma.value(Key::Ship, 2454), "natural expiry restores cloak authority");
    assert!(world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).is_empty()).await.expect("actor"), "PANIC expired naturally");
    crate::services::effects::tests::fixture::dogma_call(&mut receiver.client, "Activate", &activate).await.expect("cloak after expiry");
    let mut cloaked = false;
    for _ in 0..300 {
        if world.ball(system, ship).await.expect("receiver").cloak != 0 { cloaked = true; break; }
        assert!(world.after(system, 100).await, "actor stopped before restored cloak");
    }
    assert!(cloaked, "restored public cloak reaches the actor");
    crate::services::effects::tests::fixture::dogma_call(&mut receiver.client, "Deactivate", &deactivate).await.expect("restored public deactivate");
    let mut visible = false;
    for _ in 0..1800 {
        if world.with(system, move |actor| actor.ball(ship).is_some_and(|ball| ball.cloak == 0) && !actor.has_module_cloak(ship)).await.expect("actor") { visible = true; break; }
        assert!(world.after(system, 100).await, "actor stopped before cloak deactivation");
    }
    assert!(visible, "normal deactivation restores visibility");
    assert!(expired.dogma.value(Key::Ship, ATTR_WARP_SCRAMBLE_STATUS) == baseline_warp, "natural expiry restores warp restriction");
    let cap = crate::services::combat::groups_health::capacitor_snapshot(db, &world, system, ship).await.expect("capacitor snapshot").expect("receiver capacitor");
    let legal = world.with(system, move |actor| {
        let ball = actor.ball(ship).expect("receiver");
        let cost = warp_need * ball.mass * crate::space::dist(ball.position_at(actor.now_ms()), point) / infinity_core::consts::AU;
        actor.pilot_ball(owner).is_some_and(|pilot| pilot.id == ship)
            && ball.free && ball.cloak == 0 && ball.mode != crate::space::MODE_WARP
            && actor.visible_to(owner, destination) && !actor.interdicted(ship)
            && !crate::space::sovereignty::links::blocks(actor, ship)
            && !crate::services::effects::active_cycle::mode_locked(actor, ship)
            && actor.super_weapon_immobile_until(ship).is_none_or(|until| until <= actor.now_ms())
            && cost.is_finite() && cost <= cap.level * 0.8
    }).await.expect("actor");
    assert!(legal, "restored receiver has the same visible destination and adequate capacitor");
    assert_eq!(crate::services::ship::dispatch(&mut receiver.client, &warp_call).await.expect("warp dispatch").expect("warp after expiry"), Value::None);
    let mut in_warp = false;
    let mut arrived = false;
    for _ in 0..6000 {
        let ball = world.ball(system, ship).await.expect("receiver");
        in_warp |= ball.is_warping();
        if in_warp && ball.mode != crate::space::MODE_WARP {
            assert!(crate::space::dist(ball.pos, point) <= clearance + 2_000.0, "native warp reaches the requested destination");
            arrived = true;
            break;
        }
        assert!(world.after(system, 100).await, "actor stopped during restored warp");
    }
    if !arrived {
        let stop = Call { request: None, service: "beyonce", method: "CmdStop", args: &[], kwargs: &Value::None, bound: false, bind_params: None };
        crate::services::ship::dispatch(&mut receiver.client, &stop).await.expect("stop dispatch").expect("stop incomplete warp");
        assert!(world.after(system, 1_000).await, "actor stopped before incomplete warp cancellation");
        for _ in 0..100 {
            if world.ball(system, ship).await.is_none_or(|ball| ball.mode != crate::space::MODE_WARP) { break; }
            assert!(world.after(system, 100).await, "actor stopped while settling incomplete warp");
        }
        assert!(world.ball(system, ship).await.is_none_or(|ball| ball.mode != crate::space::MODE_WARP), "incomplete warp settled before cleanup");
    }
    assert!(in_warp && arrived, "restored warp enters flight and completes before scene cleanup");
    world.unobserve(owner);
}
