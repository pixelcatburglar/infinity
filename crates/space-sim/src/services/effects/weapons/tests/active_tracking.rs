//! Local tracking-computer scripts drive the real turret accuracy and damage consumer.
use super::*;
use crate::services::effects::tests::{active_flow::*, fixture};
use crate::services::tests::fixture::ShipItemSpec;
use infinity_core::consts::{FLAG_CARGO, FLAG_HI_SLOT_FIRST, dogma::*};

/// SDE Tracking Computer II, XL railgun, Javelin XL and Tracking Speed Script.
const COMPUTER: i32 = 15284;
const GUN: i32 = 41142;
const AMMO: i32 = 41326;
const TRACKING_SCRIPT: i32 = 29001;
/// SDE local gunneryMaxRangeFalloffTrackingSpeedBonus, not its remote counterpart.
const COMPUTER_EFFECT: i32 = 4559;

async fn shot(space: &fixture::InSpace, gun: i64, target: i64, basis: (f64, f64, f64, f64), tracking: bool) -> (f64, f64, (f64, f64, f64, f64)) {
    let world = &space.client.world;
    let ship = space.fixture.ship;
    let module = Module { id: gun, type_id: GUN, flag: FLAG_HI_SLOT_FIRST };
    let (parameters, raw) = world.with(space.system, move |s| s.with_combat_fit(ship, move |fit, _, _| turret_parameters(&fit.dogma, &module, false))).await.flatten().unwrap();
    assert!(raw.iter().sum::<f64>() > 0.0, "real loaded weapon damage");
    let (sent, done) = tokio::sync::oneshot::channel();
    world.with(space.system, move |s| {
        let source = s.sampled_ball(ship).unwrap();
        let radii = f64::from(source.radius) + f64::from(s.ball(target).unwrap().radius);
        let distance = if tracking { radii + basis.0 * 0.5 } else { radii + basis.0 + basis.1 };
        let position = [source.pos[0] + distance, source.pos[1], source.pos[2]];
        let speed = if tracking { basis.2 * 100.0 / basis.3 * distance } else { 0.0 };
        s.command(target, move |ball, _, _| {
            ball.pos = position; ball.old_pos = position;
            ball.mode = crate::space::MODE_RIGID;
            ball.vel = [0.0, speed, 0.0]; ball.old_vel = ball.vel;
            let _ = sent.send(());
            Vec::new()
        });
    }).await.unwrap();
    done.await.unwrap();
    let (source, victim, before) = world.with(space.system, move |s| (s.sampled_ball(ship).unwrap(), s.sampled_ball(target).unwrap(), s.combat_health_scalars(target).unwrap().1[0])).await.unwrap();
    let gun_effect = world.sde().types.get(GUN).expect("gun type").effects().iter().map(|e| e.effect_id)
        .find(|&id| crate::services::effects::registry::resolve(world.sde(), id)
            .is_some_and(|r| r.kind == crate::services::effects::EffectKind::Turret)).expect("gun turret effect");
    let prepared = attempt(world, space.system, ship, Some(gun), Some(i64::from(gun_effect)), GUN).await;
    let (send_chance, chance) = tokio::sync::oneshot::channel();
    let result = turret_shot_with_roll(&space.client.db, world, space.system, &source, &victim, Some(space.fixture.character), GUN, false,
        parameters, raw, None, None, prepared, move |chance| {
            let _ = send_chance.send(chance);
            // A deterministic accepted roll: actual damage scales with the real
            // consumer's computed accuracy, rather than sampling flaky hits.
            chance
        }).await.unwrap();
    assert!(matches!(result, TurretResolution::Fired { .. }));
    let chance = chance.await.unwrap();
    let after = world.with(space.system, move |s| s.combat_health_scalars(target).unwrap().1[0]).await.unwrap();
    let dealt = before - after;
    assert!(chance > 0.0 && dealt > 0.0);
    (chance, dealt, parameters)
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn local_tracking_computer_scripts_change_actual_turret_hits_and_restore_on_stop() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let tracking = sde.types.get(TRACKING_SCRIPT).unwrap();
    let range_bonus = sde.dogma.attributes_by_name("maxRangeBonusBonus").next().unwrap().attribute_id;
    let tracking_bonus = sde.dogma.attributes_by_name("trackingSpeedBonusBonus").next().unwrap().attribute_id;
    let range_script = sde.types.iter().find(|ty| ty.published == Some(true) && ty.group_id == tracking.group_id
        && ty.attribute(range_bonus).is_some_and(|v| v > 0.0) && ty.attribute(tracking_bonus).is_some_and(|v| v < 0.0)).expect("published optimal range script").type_id;
    let extra = [
        ShipItemSpec { type_id: GUN, flag_id: FLAG_HI_SLOT_FIRST, quantity: 1, singleton: true, online: true, attributes: &[] },
        ShipItemSpec { type_id: AMMO, flag_id: FLAG_CARGO, quantity: 100, singleton: false, online: false, attributes: &[] },
        ShipItemSpec { type_id: TRACKING_SCRIPT, flag_id: FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] },
        ShipItemSpec { type_id: range_script, flag_id: FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] },
    ];
    let mut space = fixture::in_space(&db, &sde, COMPUTER, COMPUTER_EFFECT, &[], &extra, None, None).await;
    let mut target_item = None;
    let result = crate::tests::catch_scenario(async {
        let ship = space.fixture.ship;
        let owner = space.fixture.character;
        crate::services::crimewatch::control::set_safety(&db, &space.client.world, owner,
            crate::services::crimewatch::control::SafetyLevel::Full).await.expect("confirm safety before firing");
        let gun = space.fixture.items[1];
        let ammo = space.fixture.items[2];
        let tracking_item = space.fixture.items[3];
        let range_item = space.fixture.items[4];
        let hull = space.client.world.with(space.system, move |s| s.ball(ship).unwrap().type_id).await.unwrap();
        let x = crate::services::tests::fixture::space_arena_x(&sde, space.system) + 1e6;
        let target = creation::positioned(&db, hull, owner, space.system, [x, 0.0, 0.0]).await.unwrap();
        target_item = Some(target);
        space.fixture.items.push(target);
        for (attribute, value) in [(ATTR_SHIELD_CAPACITY, 1e9), (ATTR_SHIELD_RECHARGE_RATE, 1e30)] {
            infinity_storage::dao::items::dogma::set_override(&db, target, attribute, value).await.unwrap();
        }
        let mut victim = fixture::ball(target, hull, owner, None, x);
        victim.signature_radius = Some(100.0);
        fixture::admit(&db, &space.client.world, space.system, victim).await;
        crate::services::tests::fixture::bind_cold(&space.client.world, space.system, hull,
            &[(owner, ship), (owner, target)]).await;
        crate::services::combat::targeting_charges::load_ammo_core(&mut space.client, ship, vec![gun], vec![ammo], Some(ship)).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while !space.client.world.with(space.system, move |s| s.loaded_effective(ship, gun).is_some_and(|v| v.2 > 0 && !v.3)).await.unwrap()
                || crate::services::combat::state().reloading.contains_key(&gun) {
                assert!(space.client.world.after(space.system, 100).await);
            }
        }).await.unwrap();
        let gun_module = Module { id: gun, type_id: GUN, flag: FLAG_HI_SLOT_FIRST };
        let basis = space.client.world.with(space.system, move |s| s.with_combat_fit(ship, move |fit, _, _| turret_parameters(&fit.dogma, &gun_module, false).0)).await.flatten().unwrap();
        assert!(basis.0 > 0.0 && basis.1 > 0.0 && basis.2 > 0.0 && basis.3 > 0.0);
        let base_tracking = shot(&space, gun, target, basis, true).await;
        let base_range = shot(&space, gun, target, basis, false).await;
        for script in [None, Some((TRACKING_SCRIPT, tracking_item)), Some((range_script, range_item))] {
            if let Some((type_id, item)) = script {
                crate::services::combat::targeting_charges::load_ammo_core(&mut space.client, ship, vec![space.module], vec![item], Some(ship)).await.unwrap();
                let module = space.module;
                tokio::time::timeout(std::time::Duration::from_secs(20), async {
                    while !space.client.world.with(space.system, move |s| s.loaded_effective(ship, module).is_some_and(|v| v.1 == type_id && v.2 == 1 && !v.3)).await.unwrap()
                        || crate::services::combat::state().reloading.contains_key(&module) {
                        assert!(space.client.world.after(space.system, 100).await);
                    }
                }).await.unwrap();
            }
            let _ = drain(&mut space);
            start(&mut space, COMPUTER_EFFECT).await;
            let on = events_until(&mut space, |events| macs(events, owner).iter().any(|r| r.0 == gun && [ATTR_MAX_RANGE, ATTR_FALLOFF, ATTR_TRACKING_SPEED].contains(&(r.1 as i32)))).await;
            assert!(ordered(&on, space.module, i64::from(COMPUTER_EFFECT), 1));
            let active_tracking = shot(&space, gun, target, basis, true).await;
            let active_range = shot(&space, gun, target, basis, false).await;
            let tracking_only = script.is_some_and(|(id, _)| id == TRACKING_SCRIPT);
            let range_only = script.is_some_and(|(id, _)| id == range_script);
            if !range_only {
                assert!(active_tracking.0 > base_tracking.0 && active_tracking.1 > base_tracking.1, "tracking must raise actual applied damage against transversal motion");
                assert!(active_tracking.2.2 > basis.2);
            } else { assert_eq!(active_tracking.2.2, basis.2); }
            if !tracking_only {
                assert!(active_range.0 > base_range.0 && active_range.1 > base_range.1, "range must raise actual applied damage beyond optimal");
                assert!(active_range.2.0 > basis.0 && active_range.2.1 > basis.1);
            } else { assert_eq!((active_range.2.0, active_range.2.1), (basis.0, basis.1)); }
            for (attribute, expected) in [(ATTR_MAX_RANGE, active_range.2.0), (ATTR_FALLOFF, active_range.2.1), (ATTR_TRACKING_SPEED, active_tracking.2.2)] {
                assert_eq!(fixture::fitted_attr(&mut space.client, gun, attribute).await, expected, "ShipGetInfo must agree with actual turret inputs");
            }
            let _ = drain(&mut space);
            stop(&mut space, COMPUTER_EFFECT).await;
            assert!(ordered(&drain(&mut space), space.module, i64::from(COMPUTER_EFFECT), 0));
            let stopped = shot(&space, gun, target, basis, false).await;
            assert_eq!(stopped.2, basis, "stop restores the real weapon consumer");
            assert!((stopped.0 - base_range.0).abs() < 1e-8);
        }
    }).await;
    if let Some(target) = target_item { space.client.world.remove_ball(space.system, target).await; }
    crate::services::crimewatch::control::clear(&db, &space.client.world, space.fixture.character).await.unwrap();
    fixture::teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
