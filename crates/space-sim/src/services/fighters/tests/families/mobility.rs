//! Effective propulsion/defense and physical micro-jump consumers.
use infinity_core::consts::dogma::*;
use marshal::Value;
use super::fixture::{Rig, close, point_value};
use super::super::fixture::run_isolated;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_propulsion_and_evasion_change_motion_and_restore_effective_defenses() {
    if run_isolated(concat!(module_path!(), "::lua_propulsion_and_evasion_change_motion_and_restore_effective_defenses")) { return; }
    // Client fighter afterburner/MWD/evasion speed and signature operands.
    for (effect, speed, signature) in [(EFFECT_EXCLUDED_6440, 2151, None),
        (EFFECT_EXCLUDED_6441, 2152, Some(2153)), (EFFECT_EXCLUDED_6439, 2224, Some(2225))] {
        let mut rig = Rig::new(effect, false).await;
        let outcome = crate::tests::catch_scenario(async {
            let source = rig.squadron;
            let attrs = [ATTR_MAX_VELOCITY, ATTR_SIGNATURE_RADIUS, ATTR_SHIELD_EM_DAMAGE_RESONANCE,
                ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE, ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE];
            let baseline = rig.attrs(source, attrs).await;
            let [bonus] = rig.attrs(source, [speed]).await;
            assert!(bonus != 0.0);
            let bloom = if let Some(attribute) = signature { rig.attrs(source, [attribute]).await[0] } else { 0.0 };
            let point = rig.point(1e8).await;
            rig.pilot.rpc("fighterMgr", "ExecuteMovementCommandOnFighters", &[Value::List(vec![Value::Int(source)]),
                Value::str("GOTO_POINT"), point_value(point)]).await.unwrap();
            rig.settle().await;
            let position = rig.world.ball(rig.carrier.system, source).await.unwrap().pos;
            rig.activate(None).await;
            let paid = rig.assert_paid_once().await;
            let active = rig.attrs(source, attrs).await;
            close(active[0], baseline[0] * (1.0 + bonus / 100.0));
            close(active[1], baseline[1] * (1.0 + bloom / 100.0));
            if effect == EFFECT_EXCLUDED_6439 {
                let multipliers = rig.attrs(source, [2118, 2119, 2120, 2121]).await;
                for index in 0..4 { close(active[index + 2], (baseline[index + 2] * multipliers[index]).max(infinity_config::game().combat.resonance_floor)); }
                assert!(active[2..] != baseline[2..], "evasion changes effective defenses");
            }
            rig.settle().await;
            let ball = rig.world.ball(rig.carrier.system, source).await.unwrap();
            close(f64::from(ball.max_vel), active[0]);
            assert!(crate::space::dist(ball.vel, [0.0; 3]) > 0.0 && crate::space::dist(ball.pos, position) > 0.0,
                "public navigation physically moves the propelled fighter");
            rig.stop().await;
            rig.settle().await;
            let restored = rig.attrs(source, attrs).await;
            for (actual, expected) in restored.into_iter().zip(baseline) { close(actual, expected); }
            close(f64::from(rig.world.ball(rig.carrier.system, source).await.unwrap().max_vel), baseline[0]);
            rig.assert_resources(paid).await;
        }).await;
        rig.finish().await;
        if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
    }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_microjump_spools_relocates_by_real_operand_and_expires_bloom() {
    if run_isolated(concat!(module_path!(), "::lua_microjump_spools_relocates_by_real_operand_and_expires_bloom")) { return; }
    let mut rig = Rig::new(EFFECT_EXCLUDED_6442, false).await;
    let outcome = crate::tests::catch_scenario(async {
        let source = rig.squadron;
        let parent = rig.carrier.ship;
        rig.world.with(rig.carrier.system, move |s| {
            let carrier = s.sampled_ball(parent).unwrap();
            let clearance = f64::from(carrier.radius + s.ball(source).unwrap().radius) * 4.0;
            s.set_ball_position(source, crate::space::add(carrier.pos, [clearance, 0.0, 0.0]), |_, _| true);
        }).await.unwrap();
        rig.pilot.rpc("fighterMgr", "ExecuteMovementCommandOnFighters", &[Value::List(vec![Value::Int(source)]), Value::str("STOP")]).await.unwrap();
        rig.settle().await;
        rig.wait(move |s| crate::space::dist(s.sampled_ball(source).unwrap().vel, [0.0; 3]) < 1.0).await;
        assert!(rig.world.with(rig.carrier.system, move |s| {
            let source = s.sampled_ball(source).unwrap();
            let carrier = s.sampled_ball(parent).unwrap();
            crate::space::dist(source.pos, carrier.pos) > f64::from(source.radius + carrier.radius)
        }).await.unwrap(), "microjump starts outside the carrier collision surface");
        let [signature, distance, bloom] = rig.attrs(source, [ATTR_SIGNATURE_RADIUS, 2154, 2156]).await;
        assert!(distance > 0.0);
        let start = rig.world.ball(rig.carrier.system, source).await.unwrap().pos;
        let point = rig.point(distance * 2.0).await;
        rig.activate(Some(point_value(point))).await;
        let paid = rig.assert_paid_once().await;
        close(rig.attrs(source, [ATTR_SIGNATURE_RADIUS]).await[0], signature * (1.0 + bloom / 100.0));
        // The spool's own public stop notice occurs only after queued relocation.
        rig.pilot.notice("OnFighterAbilitySlotDeactivated", source, rig.slot).await;
        rig.settle().await;
        let end = rig.world.ball(rig.carrier.system, source).await.unwrap().pos;
        assert!((crate::space::dist(start, end) - distance).abs() < distance * 0.01,
            "real jump distance must not be replaced by the selected point: start={start:?} end={end:?} distance={distance}");
        close(rig.attrs(source, [ATTR_SIGNATURE_RADIUS]).await[0], signature);
        rig.assert_resources(paid).await;
    }).await;
    rig.finish().await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
