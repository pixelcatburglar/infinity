//! Player point activations, seven concrete outcomes and prepaid resource safety.
use crate::services::fit::Fit;
use super::*;
use crate::services::effects::tests::fixture::{self as fx, InSpace};
use crate::services::effects::super_weapon::tests::move_to;
use crate::services::tests::fixture::ShipItemSpec;
use infinity_service::call::{Call, CallResult};
use infinity_core::consts::FLAG_CARGO;
use marshal::Value;

fn attribute(sde: &infinity_sde::Sde, name: &str) -> i32 {
    sde.dogma.attributes_by_name(name).next().expect("SDE attribute").attribute_id
}
fn published(sde: &infinity_sde::Sde, effect: i32) -> i32 {
    sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(infinity_core::consts::CATEGORY_MODULE)
        && ty.effects().iter().any(|row| row.effect_id == effect)).expect("published module").type_id
}
async fn bind_law(space: &InSpace) {
    let ship = space.fixture.ship;
    let hull = space.client.world.ball(space.system, ship).await.unwrap().type_id;
    crate::services::tests::fixture::bind_cold(&space.client.world, space.system, hull,
        &[(space.fixture.character, ship)]).await;
}
async fn rig(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, effect: i32, system: i64, fuel_units: i64) -> InSpace {
    let module = sde.types.iter().find(|ty| ty.published == Some(true)
        && ty.group_id == Some(hostile_area::GROUP_PROJECTOR)
        && ty.effects().iter().any(|row| row.effect_id == effect)).expect("published ship projector").type_id;
    let fuel = sde.types.attribute(module, ATTR_CONSUMPTION_TYPE).unwrap() as i32;
    let duration = sde.dogma.effect(effect).unwrap().duration_attribute_id.unwrap();
    let mut attrs = vec![(duration, 7_000.0), (ATTR_DOOMSDAY_AOE_DURATION, 4_500.0),
        (ATTR_DOOMSDAY_WARNING_DURATION, 200.0), (ATTR_DOOMSDAY_AOE_RANGE, 2_000.0),
        (ATTR_MAX_RANGE, 100_000.0), (ATTR_REACTIVATION_DELAY, 0.0),
        (ATTR_CONSUMPTION_QUANTITY, 3.5), (ATTR_DISALLOW_REPEATING_ACTIVATION, 1.0),
        (ATTR_ENERGY_NEUTRALIZER_AMOUNT, 600.0), (ATTR_DOOMSDAY_AOE_SIGNATURE_RADIUS, 1.0)];
    for (name, value) in [("speedFactor", -50.0), ("maxTargetRangeBonus", -50.0),
        ("scanResolutionBonus", -50.0), ("signatureRadiusBonus", 100.0),
        ("trackingSpeedBonus", -50.0), ("maxRangeBonus", -50.0), ("falloffBonus", -50.0),
        ("missileVelocityBonus", -50.0), ("explosionDelayBonus", -50.0),
        ("aoeVelocityBonus", -50.0), ("aoeCloudSizeBonus", 50.0)] {
        attrs.push((attribute(sde, name), value));
    }
    attrs.extend(crate::services::effects::ecm::JAM_STRENGTH.map(|id| (id, 1e12)));
    let fuel = [ShipItemSpec { type_id: fuel, flag_id: FLAG_CARGO, quantity: fuel_units,
        singleton: false, online: false, attributes: &[] }];
    let space = fx::in_space(db, sde, module, effect, &attrs, &fuel, Some(system), None).await;
    bind_law(&space).await;
    crate::services::crimewatch::control::set_safety(db, &space.client.world, space.fixture.character,
        crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
    space
}
async fn fire(space: &mut InSpace, effect: i32, point: V3) -> CallResult {
    let args = [Value::Int(space.module), Value::Int(i64::from(effect)),
        Value::tuple(point.into_iter().map(Value::Float).collect::<Vec<_>>())];
    let kwargs = Value::Dict(vec![]);
    crate::services::super_weapon::dispatch(&mut space.client, &Call { request: None, service: "superWeaponMgr",
        method: "ActivateSinglePointTargetedModule", args: &args, kwargs: &kwargs, bound: false, bind_params: None }).await.unwrap()
}
async fn fuel(space: &InSpace) -> i64 {
    let item = space.fixture.items[1];
    space.client.db.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get("quantity")
}
async fn values(space: &InSpace) -> [f64; 6] {
    let (ship, module) = (space.fixture.ship, space.module);
    space.client.world.with(space.system, move |s| s.with_combat_fit(ship, |fit, key, _| [
        fit.dogma.value(key, ATTR_MAX_VELOCITY), fit.dogma.value(key, ATTR_MAX_TARGET_RANGE),
        fit.dogma.value(key, ATTR_SCAN_RESOLUTION), fit.dogma.value(key, ATTR_SIGNATURE_RADIUS),
        fit.dogma.value(Key::Module(module), ATTR_TRACKING_SPEED), fit.dogma.value(Key::Module(module), ATTR_MAX_RANGE),
    ]).unwrap()).await.unwrap()
}
async fn status(space: &InSpace) -> (bool, bool) {
    let target = space.fixture.ship;
    space.client.world.with(space.system, move |s| (
        crate::services::combat::jamming::is_jammed(target, s.now_ms()), s.interdicted(target))).await.unwrap()
}

/// The accepted RPC queues prepayment; the actor beacon proves it committed
/// and armed the firing even when the database is slower than the warning.
async fn wait_armed(space: &InSpace) {
    let module = space.module;
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while !space.client.world.with(space.system, move |s| s.contains(module)).await.unwrap() {
            assert!(space.client.world.after(space.system, 100).await);
        }
    }).await.expect("prepaid area firing armed");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn seven_ship_projectors_pay_once_land_real_outcomes_and_restore() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = sde.map.systems().find(|row| row.security.is_some_and(|value| value < 0.0)
        && sde.map.celestials(row.solar_system_id).any(|ball| ball.x.is_some())).unwrap().solar_system_id;
    let gun = published(&sde, EFFECT_TARGET_ATTACK);
    for effect in hostile_area::EFFECTS {
        let mut source = rig(&db, &sde, effect, system, 100).await;
        let world = source.client.world.clone();
        let gun_attrs = [(ATTR_TRACKING_SPEED, 1.0), (ATTR_MAX_RANGE, 50_000.0)];
        let mut target = fx::in_space(&db, &sde, gun, EFFECT_TARGET_ATTACK, &gun_attrs, &[], Some(system), Some(&world)).await;
        let mut second = fx::in_space(&db, &sde, gun, EFFECT_TARGET_ATTACK, &gun_attrs, &[], Some(system), Some(&world)).await;
        bind_law(&target).await;
        bind_law(&second).await;
        let outcome = crate::tests::catch_scenario(async {
            for victim in [&mut target, &mut second] {
                let ship = victim.fixture.ship;
                for (attr, value) in [(ATTR_MAX_VELOCITY, 1_000.0), (ATTR_MAX_TARGET_RANGE, 100_000.0),
                    (ATTR_SCAN_RESOLUTION, 1_000.0), (ATTR_SIGNATURE_RADIUS, 1_000.0), (ATTR_RECHARGE_RATE, 1e15)] {
                    fx::gm_value(&mut victim.client, ship, attr, value).await;
                }
            }
            let origin = world.ball(system, source.fixture.ship).await.unwrap().pos;
            let point = crate::space::add(origin, [10_000.0, 0.0, 0.0]);
            move_to(&target, point).await;
            move_to(&second, crate::space::add(point, [500.0, 0.0, 0.0])).await;
            let before = values(&target).await;
            let second_before = values(&second).await;
            let target_id = target.fixture.ship;
            let cap_before = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, target_id).await.unwrap().unwrap().level;
            crate::services::combat::tests::remote_repair_db::set_locked_target(target.fixture.character, source.fixture.ship, true);
            let fit = Fit::load_in_space(&db, &world, system, source.fixture.character, source.fixture.ship).await.unwrap();
            let bill = fit.dogma.value(Key::Module(source.module), ATTR_CONSUMPTION_QUANTITY).ceil() as i64;
            let old_fuel = fuel(&source).await;
            fire(&mut source, effect, point).await.unwrap();
            wait_armed(&source).await;
            assert!(world.after(system, 1_400).await);
            assert_eq!(fuel(&source).await, old_fuel - bill, "one fitted bill for {effect}");
            let during = values(&target).await;
            let second_during = values(&second).await;
            match effect {
                EFFECT_EXCLUDED_6476 => { assert!(during[0] < before[0]); assert!(second_during[0] < second_before[0]); }
                EFFECT_EXCLUDED_6481 => { assert!(during[1] < before[1]); assert!(during[2] < before[2]); }
                EFFECT_EXCLUDED_6478 => assert!(during[3] > before[3]),
                EFFECT_EXCLUDED_6479 => { assert!(during[4] < before[4]); assert!(during[5] < before[5]); assert!(second_during[4] < second_before[4]); }
                EFFECT_EXCLUDED_6513 => {
                    assert!(status(&target).await.0);
                    assert!(crate::services::combat::targeting_charges::targets_of(target.fixture.character).is_empty());
                }
                EFFECT_EXCLUDED_6482 => { assert!(status(&target).await.1); assert!(status(&second).await.1); }
                EFFECT_EXCLUDED_6477 => {
                    let cap = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, target_id).await.unwrap().unwrap().level;
                    assert!(cap_before - cap > 500.0, "real fitted neutralization");
                }
                _ => unreachable!(),
            }
            // A receiver can leave the stationary sphere while the other stays.
            // This is a real native action, not a timer or projection edit.
            move_to(&target, crate::space::add(point, [10_000.0, 0.0, 0.0])).await;
            assert!(world.after(system, 1_100).await);
            for (old, restored) in before.into_iter().zip(values(&target).await) {
                assert!((old - restored).abs() < old.abs().max(1.0) * 1e-6, "area exit restores {effect}");
            }
            assert_eq!(status(&target).await, (false, false));
            assert!(world.after(system, 5_500).await);
            assert_eq!(fuel(&source).await, old_fuel - bill, "no automatic repeat or second bill");
            assert_eq!(status(&second).await, (false, false));
            for (old, restored) in second_before.into_iter().zip(values(&second).await) {
                assert!((old - restored).abs() < old.abs().max(1.0) * 1e-6, "expiry restores {effect}");
            }
            if effect == EFFECT_EXCLUDED_6477 {
                let cap = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, target_id).await.unwrap().unwrap().level;
                assert!((cap_before - cap - 600.0).abs() < 1.0, "neut is one instant pulse");
            }
        }).await;
        fx::teardown(&db, second).await;
        fx::teardown(&db, target).await;
        fx::teardown(&db, source).await;
        if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn projector_range_point_flag_and_missing_fuel_refuse_without_loss() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = sde.map.systems().find(|row| row.security.is_some_and(|value| value < 0.0)
        && sde.map.celestials(row.solar_system_id).any(|ball| ball.x.is_some())).unwrap().solar_system_id;
    let effect = EFFECT_EXCLUDED_6476;
    let mut source = rig(&db, &sde, effect, system, 1).await;
    let world = source.client.world.clone();
    let gun = published(&sde, EFFECT_TARGET_ATTACK);
    let target = fx::in_space(&db, &sde, gun, EFFECT_TARGET_ATTACK, &[], &[], Some(system), Some(&world)).await;
    bind_law(&target).await;
    let outcome = crate::tests::catch_scenario(async {
        let origin = world.ball(system, source.fixture.ship).await.unwrap().pos;
        let point = crate::space::add(origin, [10_000.0, 0.0, 0.0]);
        move_to(&target, point).await;
        let before = values(&target).await;
        let cap_before = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, source.fixture.ship).await.unwrap().unwrap().level;
        assert!(fire(&mut source, effect, crate::space::add(origin, [1e9, 0.0, 0.0])).await.is_err());
        fx::gm_value(&mut source.client, source.module, hostile_area::ATTR_IS_POINT_TARGETED, 0.0).await;
        assert!(fire(&mut source, effect, point).await.is_err());
        fx::gm_value(&mut source.client, source.module, hostile_area::ATTR_IS_POINT_TARGETED, 1.0).await;
        let _ = fire(&mut source, effect, point).await;
        assert!(world.after(system, 2_000).await);
        assert_eq!(fuel(&source).await, 1, "unavailable prepaid bill cannot consume a partial stack");
        assert_eq!(values(&target).await, before, "refusal lands no web");
        assert!(!world.with(system, move |s| s.contains(source.module)).await.unwrap(), "no effect beacon on refusal");
        let cap_after = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, source.fixture.ship).await.unwrap().unwrap().level;
        assert!((cap_after - cap_before).abs() < 1.0, "refused prepayment restores capacitor");
    }).await;
    fx::teardown(&db, target).await;
    fx::teardown(&db, source).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn fitted_empire_restriction_and_safety_refuse_before_prepaid_bill() {
    use crate::services::crimewatch::control::{self, SafetyLevel};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = sde.map.systems().find(|row| row.security.is_some_and(|value| value > 0.0 && value < 0.45)
        && sde.map.celestials(row.solar_system_id).any(|ball| ball.x.is_some())).unwrap().solar_system_id;
    let effect = EFFECT_EXCLUDED_6476;
    let mut source = rig(&db, &sde, effect, system, 100).await;
    let world = source.client.world.clone();
    let gun = published(&sde, EFFECT_TARGET_ATTACK);
    let target = fx::in_space(&db, &sde, gun, EFFECT_TARGET_ATTACK, &[], &[], Some(system), Some(&world)).await;
    bind_law(&target).await;
    let outcome = crate::tests::catch_scenario(async {
        let origin = world.ball(system, source.fixture.ship).await.unwrap().pos;
        let point = crate::space::add(origin, [10_000.0, 0.0, 0.0]);
        move_to(&target, point).await;
        let before = values(&target).await;
        let old_fuel = fuel(&source).await;
        let module = source.module;
        fx::gm_value(&mut source.client, module, ATTR_DISALLOW_IN_EMPIRE_SPACE, 1.0).await;
        assert!(fire(&mut source, effect, point).await.is_err(), "fitted empire restriction");
        assert_eq!(fuel(&source).await, old_fuel);
        fx::gm_value(&mut source.client, module, ATTR_DISALLOW_IN_EMPIRE_SPACE, 0.0).await;
        control::set_safety(&db, &world, source.fixture.character, SafetyLevel::Full).await.unwrap();
        let _ = fire(&mut source, effect, point).await;
        assert!(world.after(system, 1_000).await);
        assert_eq!(values(&target).await, before, "safety refusal lands no payload");
        assert_eq!(fuel(&source).await, old_fuel, "safety refusal predates fuel debit");
        assert!(!world.with(system, move |s| s.contains(module)).await.unwrap());
        assert!(std::iter::from_fn(|| source.rx.try_recv().ok()).any(|(name, args)|
            name == "OnRemoteMessage" && args.get(1).and_then(|value| value.get("notify"))
                == Some(&Value::unicode(messages::crimewatch::SAFETY_PREVENTS_ACTION))));
        control::set_safety(&db, &world, source.fixture.character, SafetyLevel::None).await.unwrap();
        fire(&mut source, effect, point).await.unwrap();
        wait_armed(&source).await;
        assert!(world.after(system, 1_400).await);
        assert!(values(&target).await[0] < before[0], "same real point request with admitted safety lands");
        assert!(fuel(&source).await < old_fuel, "only the admitted request pays");
    }).await;
    fx::teardown(&db, target).await;
    fx::teardown(&db, source).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
