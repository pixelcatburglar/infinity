//! Real auxiliary activations preserve steering while enforcing only their
//! SDE warp/commitment modifiers. No stationary ship-mode policy is borrowed.
use super::*;
use infinity_core::consts::dogma::{auxiliary::*, ATTR_WARP_SCRAMBLE_STATUS, EFFECT_CLOAKING_PROTOTYPE};
use infinity_service::call::{Call, CallError};

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn auxiliary_cycles_keep_motion_and_obey_warp_cloak_and_exit_constraints() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    for effect in [EFFECT_NETWORKED_SENSOR_ARRAY, EFFECT_INTEGRATED_SENSOR_ARRAY,
        EFFECT_ZERO_POINT_MASS_ENTANGLER, EFFECT_POWER_SYSTEM_POLARIZATION] {
        let ty = sde.types.get(module_type(&sde, effect)).expect("auxiliary type");
        let fuel = crate::services::inventory::fuel::requirement(
            ty.attribute(infinity_core::consts::dogma::ATTR_CONSUMPTION_TYPE).unwrap_or(0.0),
            ty.attribute(infinity_core::consts::dogma::ATTR_CONSUMPTION_QUANTITY).unwrap_or(0.0),
        ).expect("SDE fuel requirement");
        let supplies: Vec<_> = fuel.into_iter().map(|(type_id, units)| ShipItemSpec {
            type_id, flag_id: infinity_core::consts::FLAG_CARGO, quantity: units * 2,
            singleton: false, online: false, attributes: &[],
        }).collect();
        scenario_spec(effect, &[(infinity_core::consts::dogma::ATTR_DURATION, 5_000.0)], &supplies, async |space, sde, db| {
            let (system, ship, owner, module) = (space.system, space.fixture.ship, space.fixture.character, space.module);
            let cloak_type = module_type(sde, EFFECT_CLOAKING_PROTOTYPE);
            let cloak_flag = infinity_core::consts::FLAG_HI_SLOT_FIRST + 1;
            let cloak = effects_fixture::item(db, cloak_type, owner, ship, cloak_flag, 1, true, true).await.expect("fitted cloak");
            let skills = infinity_social::skills::requirements::requirements(sde, cloak_type).collect();
            crate::services::skills::gm::apply(&mut space.client, owner,
                infinity_social::skills::gm::Change::Set(skills)).await.expect("cloak skills");
            effects_fixture::publish_fit(db, &space.client.world, system, owner, ship).await;
            let args = [Value::Float(1.0), Value::Float(0.0), Value::Float(0.0)];
            crate::services::dispatch(&mut space.client, &Call { request: None, service: "beyonce", method: "CmdGotoDirection",
                args: &args, kwargs: &Value::None, bound: false, bind_params: None }).await.expect("start steering");
            assert!(space.client.world.after(system, 1_100).await);
            let moving = space.client.world.ball(system, ship).await.expect("ship");
            assert_ne!(moving.mode, crate::space::MODE_STOP, "baseline steering");
            let base = space.client.world.with(system, move |s| s.resident_fit(ship, |fit, _|
                fit.dogma.value(infinity_dogma::Key::Ship, ATTR_WARP_SCRAMBLE_STATUS))).await.flatten().expect("fit");
            let name = effect_name(sde, effect);
            activate(space, &name, module).await;
            let mut accepted = false;
            for _ in 0..50 {
                accepted = space.client.world.with(system, move |s| s.resident_fit(ship, |fit, _|
                    fit.dogma.module_state(module) == Some((true, true)))).await.flatten().unwrap_or(false);
                if accepted { break; }
                assert!(space.client.world.after(system, 100).await);
            }
            assert!(accepted, "auxiliary accepted");
            let (warp_status, commitment, exit_allowed, stationary) = space.client.world.with(system, move |s| {
                let (warp, commitment) = s.resident_fit(ship, |fit, _| (
                    fit.dogma.value(infinity_dogma::Key::Ship, ATTR_WARP_SCRAMBLE_STATUS),
                    early_deactivation_locked(&fit.dogma, owner, cloak))).expect("fit");
                (warp, commitment, s.authorize_own_hull_exit(owner, ship).is_ok(), mode_locked(s, ship))
            }).await.expect("actor");
            assert!(warp_status > base, "SDE warp restriction applies");
            assert!(!stationary, "auxiliary is not a stationary ship mode");
            assert_eq!(space.client.world.ball(system, ship).await.expect("ship").mode, moving.mode, "activation must not Stop");
            let committed = effect != EFFECT_ZERO_POINT_MASS_ENTANGLER;
            assert_eq!(commitment, committed, "only actual 906 modules prevent cloak");
            assert_eq!(exit_allowed, !committed, "only actual 906 modules prevent hull exit");
            let destination = sde.map.celestials(system).find(|row| row.x.is_some()).expect("celestial").item_id;
            let warp_args = [Value::str("item"), Value::Int(destination)];
            let refusal = crate::services::dispatch(&mut space.client, &Call { request: None, service: "beyonce", method: "CmdWarpToStuff",
                args: &warp_args, kwargs: &Value::None, bound: false, bind_params: None }).await;
            assert!(matches!(refusal, Err(CallError::User { msg, dict }) if msg == messages::MSG_CUSTOM_NOTIFY
                && dict.iter().any(|(_, value)| value == &Value::unicode(messages::effects::WARP_SCRAMBLED))), "warp uses the existing ship attribute gate");
            if committed {
                let cloak_args = [Value::Int(cloak), Value::str(effect_name(sde, EFFECT_CLOAKING_PROTOTYPE)), Value::None, Value::Int(1)];
                let refusal = effects_fixture::dogma_call(&mut space.client, "Activate", &cloak_args).await;
                assert!(matches!(refusal, Err(CallError::User { msg, dict }) if msg == messages::MSG_CUSTOM_NOTIFY
                    && dict.iter().any(|(_, value)| value == &Value::unicode(messages::effects::CLOAK_UNSUITABLE))), "cloak refuses a live commitment");
            }
            let _ = drain(&mut space.rx);
            effects_fixture::dogma_call(&mut space.client, "Deactivate", &[Value::Int(module), Value::str(name)]).await.expect("request stop");
            // Deactivate only disables repeat. The accepted modifier cycle
            // and its effective commitment must survive an actor advance.
            assert!(space.client.world.after(system, 300).await);
            let retained = space.client.world.with(system, move |s| {
                let fit = s.resident_fit(ship, |fit, _| (
                    fit.dogma.module_state(module),
                    fit.dogma.value(infinity_dogma::Key::Ship, ATTR_WARP_SCRAMBLE_STATUS),
                    early_deactivation_locked(&fit.dogma, owner, cloak))).expect("fit");
                (fit, s.authorize_own_hull_exit(owner, ship).is_ok(), mode_locked(s, ship))
            }).await.expect("actor");
            assert_eq!(retained, ((Some((true, true)), warp_status, committed), !committed, false),
                "stop request preserves active modifier, warp restriction and actual 906 locks until cycle end");
            let before_expiry = drain(&mut space.rx);
            assert_eq!(godma(&before_expiry, module, i64::from(effect), 0), 0, "no early Godma stop");
            until(&space.client.world, system, 8_000, || !combat::state().active.contains_key(&module)).await;
            let restored = space.client.world.with(system, move |s| {
                let fit = s.resident_fit(ship, |fit, _| (
                    fit.dogma.module_state(module),
                    fit.dogma.value(infinity_dogma::Key::Ship, ATTR_WARP_SCRAMBLE_STATUS),
                    early_deactivation_locked(&fit.dogma, owner, cloak))).expect("fit");
                (fit, s.authorize_own_hull_exit(owner, ship).is_ok())
            }).await.expect("actor");
            assert_eq!(restored, ((Some((true, false)), base, false), true),
                "cycle retirement removes active modifier, warp restriction and commitment");
            assert_eq!(record(module), Record::None, "no invented cooldown for modules without 669");
        }).await;
    }
}
