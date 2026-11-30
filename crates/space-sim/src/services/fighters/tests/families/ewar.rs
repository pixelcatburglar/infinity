//! Public targeted electronic-warfare consumers and their retirement.
use infinity_core::consts::dogma::*;
use marshal::Value;
use super::fixture::{Rig, close};
use super::super::fixture::run_isolated;
use infinity_sde::dogma::python_effects::fighters as operands;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_web_tackle_and_disruption_apply_live_operands_and_restore_warp() {
    if run_isolated(concat!(module_path!(), "::lua_web_tackle_and_disruption_apply_live_operands_and_restore_warp")) { return; }
    for effect in [EFFECT_EXCLUDED_6435, EFFECT_EXCLUDED_6464, EFFECT_EXCLUDED_6436] {
        let mut rig = Rig::new(effect, true).await;
        let outcome = crate::tests::catch_scenario(async {
            let target = rig.target_id();
            let source = rig.squadron;
            let position = rig.world.ball(rig.carrier.system, source).await.unwrap().pos;
            rig.place_target(position).await;
            let baseline = rig.attrs(target, [ATTR_MAX_VELOCITY, ATTR_WARP_SCRAMBLE_STATUS]).await;
            if effect != EFFECT_EXCLUDED_6435 { close(baseline[1], 0.0); }
            let speed_operand = rig.carrier.sde.dogma.effect(effect).unwrap().modifiers().iter()
                .find(|row| row.modified == ATTR_MAX_VELOCITY).map(|row| row.modifying);
            let count = rig.world.with(rig.carrier.system, move |s| s.installed_squadron(source).unwrap().0.live()).await.unwrap();
            let penalty = if let Some(attribute) = speed_operand {
                (rig.attrs(source, [attribute]).await[0] * count as f64).max(-100.0)
            } else { 0.0 };
            let resistance = if let Some(attribute) = operands::profile(effect).unwrap().resistance {
                match operands::pointer(rig.attrs(source, [attribute]).await[0]).unwrap() {
                    Some(attribute) => rig.attrs(target, [attribute]).await[0], None => 1.0,
                }
            } else { 1.0 };
            rig.activate(Some(Value::Int(target))).await;
            let paid = rig.assert_paid_once().await;
            let active = rig.attrs(target, [ATTR_MAX_VELOCITY, ATTR_WARP_SCRAMBLE_STATUS]).await;
            close(active[0], baseline[0] * (1.0 + penalty * resistance / 100.0));
            if speed_operand.is_some() { assert!(active[0] < baseline[0], "native squadron web"); }
            rig.settle().await;
            close(f64::from(rig.world.ball(rig.carrier.system, target).await.unwrap().max_vel), active[0]);
            let destination = rig.world.with(rig.carrier.system, move |s| {
                let position = s.sample_position(target).unwrap();
                s.balls().filter(|ball| s.sde().unwrap().types.get(ball.type_id).and_then(|ty| ty.group_id)
                    == Some(infinity_core::consts::GROUP_PLANET))
                    .max_by(|a, b| crate::space::dist(a.pos, position).total_cmp(&crate::space::dist(b.pos, position))).unwrap().id
            }).await.unwrap();
            if effect != EFFECT_EXCLUDED_6435 {
                assert!(active[1] > 0.0);
                let owner = rig.target.as_ref().unwrap().0.owner;
                assert!(rig.world.with(rig.carrier.system, move |s| s.visible_to(owner, destination)).await.unwrap());
                let (_, pilot) = rig.target.as_mut().unwrap();
                let result = pilot.rpc("beyonce", "CmdWarpToStuff", &[Value::str("item"), Value::Int(destination)]).await;
                assert!(matches!(&result, Err(infinity_service::call::CallError::User { dict, .. })
                    if dict.iter().any(|(_, value)| *value == Value::unicode(infinity_core::messages::effects::WARP_SCRAMBLED))),
                    "actual warp command must be refused by fighter points: {result:?}");
                assert_ne!(rig.world.ball(rig.carrier.system, target).await.unwrap().mode, crate::space::MODE_WARP);
            }
            rig.stop().await;
            rig.settle().await;
            let restored = rig.attrs(target, [ATTR_MAX_VELOCITY, ATTR_WARP_SCRAMBLE_STATUS]).await;
            for (actual, expected) in restored.into_iter().zip(baseline) { close(actual, expected); }
            rig.assert_resources(paid).await;
            if effect != EFFECT_EXCLUDED_6435 {
                let (_, pilot) = rig.target.as_mut().unwrap();
                pilot.rpc("beyonce", "CmdWarpToStuff", &[Value::str("item"), Value::Int(destination)]).await.unwrap();
                rig.wait(move |s| s.ball(target).is_some_and(|ball| ball.mode == crate::space::MODE_WARP)).await;
            }
        }).await;
        rig.finish().await;
        if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
    }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_ecm_clears_real_locks_blocks_acquisition_and_expires() {
    if run_isolated(concat!(module_path!(), "::lua_ecm_clears_real_locks_blocks_acquisition_and_expires")) { return; }
    let mut rig = Rig::new(EFFECT_EXCLUDED_6437, true).await;
    let outcome = crate::tests::catch_scenario(async {
        let target = rig.target_id();
        let source = rig.squadron;
        let destination = rig.carrier.ship;
        let position = rig.world.ball(rig.carrier.system, source).await.unwrap().pos;
        rig.place_target(position).await;
        let (victim, pilot) = rig.target.as_mut().unwrap();
        let owner = victim.owner;
        pilot.lock(destination).await;
        assert!(crate::services::combat::targeting_charges::has_target(owner, destination));
        let sensors = rig.attrs(target, [ATTR_SCAN_GRAVIMETRIC_STRENGTH, ATTR_SCAN_LADAR_STRENGTH,
            ATTR_SCAN_MAGNETOMETRIC_STRENGTH, ATTR_SCAN_RADAR_STRENGTH]).await;
        let strengths = rig.attrs(source, operands::ECM_STRENGTH).await;
        let (index, defense) = sensors.into_iter().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        let count = rig.world.with(rig.carrier.system, move |s| s.installed_squadron(source).unwrap().0.live()).await.unwrap();
        let pointer = operands::pointer(rig.attrs(source, [operands::profile(EFFECT_EXCLUDED_6437).unwrap().resistance.unwrap()]).await[0]).unwrap();
        let resistance = if let Some(attribute) = pointer { rig.attrs(target, [attribute]).await[0] } else { 1.0 };
        assert!(strengths[index] < defense && strengths[index] * count as f64 * resistance >= defense,
            "deterministic squadron success, not a random single-member roll");
        rig.activate(Some(Value::Int(target))).await;
        rig.wait(move |s| crate::services::combat::jamming::is_jammed(target, s.now_ms())).await;
        let paid = rig.assert_paid_once().await;
        assert!(!crate::services::combat::targeting_charges::has_target(owner, destination));
        let (_, pilot) = rig.target.as_mut().unwrap();
        assert!(pilot.rpc("dogmaIM", "AddTarget", &[Value::Int(destination)]).await.is_err(), "ECM blocks actual lock acquisition");
        rig.stop().await;
        // Stopping future rolls does not erase the accepted jam's lifetime.
        rig.wait(move |s| !crate::services::combat::jamming::is_jammed(target, s.now_ms())).await;
        let (_, pilot) = rig.target.as_mut().unwrap();
        pilot.lock(destination).await;
        rig.assert_resources(paid).await;
    }).await;
    rig.finish().await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_neutralizer_drains_real_target_capacitor_once_then_stops() {
    if run_isolated(concat!(module_path!(), "::lua_neutralizer_drains_real_target_capacitor_once_then_stops")) { return; }
    let mut rig = Rig::new(EFFECT_EXCLUDED_6434, true).await;
    let outcome = crate::tests::catch_scenario(async {
        let target = rig.target_id();
        let position = rig.world.ball(rig.carrier.system, rig.squadron).await.unwrap().pos;
        rig.place_target(position).await;
        let before = crate::services::combat::groups_health::capacitor_snapshot(&rig.carrier.db, &rig.world, rig.carrier.system, target).await.unwrap().unwrap();
        let [amount] = rig.attrs(rig.squadron, [operands::NEUT_AMOUNT]).await;
        assert!(amount > 0.0 && before.level >= amount);
        rig.activate(Some(Value::Int(target))).await;
        let paid = rig.assert_paid_once().await;
        rig.stop().await;
        let after = crate::services::combat::groups_health::capacitor_snapshot(&rig.carrier.db, &rig.world, rig.carrier.system, target).await.unwrap().unwrap();
        assert!(after.level < before.level, "real capacitor debit, not merely an admitted slot");
        rig.settle().await;
        let stopped = crate::services::combat::groups_health::capacitor_snapshot(&rig.carrier.db, &rig.world, rig.carrier.system, target).await.unwrap().unwrap();
        assert!(stopped.level >= after.level, "no drain after public deactivation");
        rig.assert_resources(paid).await;
    }).await;
    rig.finish().await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
