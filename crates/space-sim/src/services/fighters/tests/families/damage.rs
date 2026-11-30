//! Native member damage and a real bomb's flight/area terminal through Lua.
use infinity_core::consts::dogma::*;
use marshal::Value;
use infinity_sde::dogma::python_effects::fighters as operands;
use super::fixture::{Rig, close, point_value};
use super::super::fixture::run_isolated;

fn remaining(s: &mut crate::space::System, target: i64) -> f64 {
    s.combat_condition_snapshot(target).unwrap().single().unwrap().now.into_iter().sum()
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_attack_and_missile_apply_each_live_member_hit_and_stop_future_damage() {
    if run_isolated(concat!(module_path!(), "::lua_attack_and_missile_apply_each_live_member_hit_and_stop_future_damage")) { return; }
    for effect in [EFFECT_EXCLUDED_6465, EFFECT_EXCLUDED_6431] {
        let mut rig = Rig::new(effect, true).await;
        let outcome = crate::tests::catch_scenario(async {
            let source = rig.squadron;
            let target = rig.target_id();
            let position = rig.world.ball(rig.carrier.system, source).await.unwrap().pos;
            rig.place_target(position).await;
            let damage = if effect == EFFECT_EXCLUDED_6465 { operands::ATTACK_DAMAGE } else { operands::SALVO_DAMAGE };
            let application = if effect == EFFECT_EXCLUDED_6465 { operands::ATTACK_APPLICATION } else { operands::SALVO_APPLICATION };
            let raw = rig.attrs(source, damage).await;
            let [multiplier, cloud, _, _, _] = rig.attrs(source, application).await;
            assert!(rig.attrs(target, [ATTR_SIGNATURE_RADIUS]).await[0] >= cloud);
            let resonances = rig.attrs(target, [ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE,
                ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE]).await;
            let resistance = if let Some(attribute) = operands::profile(effect).unwrap().resistance {
                match operands::pointer(rig.attrs(source, [attribute]).await[0]).unwrap() {
                    Some(attribute) => rig.attrs(target, [attribute]).await[0], None => 1.0,
                }
            } else { 1.0 };
            let count = rig.world.with(rig.carrier.system, move |s| s.installed_squadron(source).unwrap().0.live()).await.unwrap();
            let expected = raw.into_iter().zip(resonances).map(|(damage, resonance)| damage * resonance).sum::<f64>()
                * multiplier * resistance * count as f64;
            assert!(expected > 0.0);
            let before = rig.world.with(rig.carrier.system, move |s| remaining(s, target)).await.unwrap();
            rig.activate(Some(Value::Int(target))).await;
            rig.wait(move |s| before - remaining(s, target) >= expected * 0.999).await;
            let paid = rig.assert_paid_once().await;
            rig.stop().await;
            let after = rig.world.with(rig.carrier.system, move |s| remaining(s, target)).await.unwrap();
            close(before - after, expected);
            rig.settle().await;
            close(rig.world.with(rig.carrier.system, move |s| remaining(s, target)).await.unwrap(), after);
            rig.assert_resources(paid).await;
        }).await;
        rig.finish().await;
        if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
    }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_bomb_survives_stop_flies_to_terminal_and_applies_one_real_blast() {
    if run_isolated(concat!(module_path!(), "::lua_bomb_survives_stop_flies_to_terminal_and_applies_one_real_blast")) { return; }
    let mut rig = Rig::new(EFFECT_EXCLUDED_6485, true).await;
    let outcome = crate::tests::catch_scenario(async {
        let source = rig.squadron;
        let target = rig.target_id();
        rig.pilot.rpc("fighterMgr", "ExecuteMovementCommandOnFighters", &[Value::List(vec![Value::Int(source)]), Value::str("STOP")]).await.unwrap();
        rig.settle().await;
        let (velocity, delay, raw) = rig.world.with(rig.carrier.system, move |s| s.with_combat_fit(source, |fit, key, _| {
            let bomb = operands::pointer(fit.dogma.value(key, operands::BOMB_TYPE)).unwrap().unwrap();
            let value = |attribute| fit.dogma.charge_value(0, bomb, attribute, infinity_dogma::SourceScope::All);
            (value(ATTR_MAX_VELOCITY), value(ATTR_EXPLOSION_DELAY), crate::services::combat::ATTR_DAMAGE.map(value))
        }).unwrap()).await.unwrap();
        assert!(velocity > 0.0 && delay > 0.0);
        let point = rig.point(velocity * infinity_core::time::ms_to_seconds(delay)).await;
        rig.place_target(point).await;
        let resonances = rig.attrs(target, [ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE,
            ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE]).await;
        let count = rig.world.with(rig.carrier.system, move |s| s.installed_squadron(source).unwrap().0.live()).await.unwrap();
        let expected = raw.into_iter().zip(resonances).map(|(damage, resonance)| damage * resonance).sum::<f64>() * count as f64;
        assert!(expected > 0.0);
        let before = rig.world.with(rig.carrier.system, move |s| remaining(s, target)).await.unwrap();
        rig.activate(Some(point_value(point))).await;
        let paid = rig.assert_paid_once().await;
        let (flight, start) = rig.world.with(rig.carrier.system, move |s| {
            let flights: Vec<_> = s.balls().filter(|ball| ball.slim.iter().any(|(key, value)|
                *key == "sourceShipID" && *value == Value::Int(source))).map(|ball| (ball.id, ball.pos)).collect();
            assert_eq!(flights.len(), 1);
            flights[0]
        }).await.unwrap();
        rig.stop().await;
        assert!(rig.world.ball(rig.carrier.system, flight).await.is_some(), "stopping future launches does not cancel a paid bomb");
        rig.settle().await;
        let flying = rig.world.ball(rig.carrier.system, flight).await.expect("real positive bomb flight");
        assert!(crate::space::dist(flying.pos, start) > 0.0, "native straight-flight motion");
        rig.wait(move |s| !s.contains(flight) && before - remaining(s, target) >= expected * 0.999).await;
        let after = rig.world.with(rig.carrier.system, move |s| remaining(s, target)).await.unwrap();
        close(before - after, expected);
        rig.settle().await;
        close(rig.world.with(rig.carrier.system, move |s| remaining(s, target)).await.unwrap(), after);
        rig.assert_resources(paid).await;
    }).await;
    rig.finish().await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
