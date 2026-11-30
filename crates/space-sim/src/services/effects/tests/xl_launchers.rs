//! Real XL launcher consumers: public overload/activation, inventory reload,
//! native missile flight, damage and actor heat checkpoints. Static identities
//! are the SDE Phoenix and the three ordinary T1 launcher/charge pairs.
//! No alternate missile or heat pipeline is installed by these tests.
use super::fixture;
use crate::services::{combat, effects::{fitting, heat}, fit::Fit};
use crate::services::tests::fixture::{create_ship, cleanup_ship, resident_module_condition, ShipItemSpec, ShipLocation};
use infinity_core::consts::{CATEGORY_MODULE, CATEGORY_CHARGE, CATEGORY_SHIP, FLAG_CARGO, FLAG_HI_SLOT_FIRST, dogma::*};
use infinity_dogma::Key;
use infinity_service::call::CallError;
use marshal::Value;

/// SDE Phoenix: natural fitting resources accommodate each capital launcher.
const PHOENIX: i32 = 19726;
/// SDE Thermodynamics and requiredThermoDynamicsSkill.
const THERMODYNAMICS: i32 = 28164;
const REQUIRED_THERMODYNAMICS: i32 = 1212;
/// SDE overloadRof effect category.
const OVERLOAD_CATEGORY: i32 = 5;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn xl_torpedo_overheated_flight_damage_and_stop() { consumer(20539, 17857, 524).await; }

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn xl_cruise_overheated_flight_damage_and_stop() { consumer(32444, 2178, 1674).await; }

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn rapid_torpedo_overheated_flight_damage_and_stop() { consumer(37288, 267, 1673).await; }

async fn consumer(module_type: i32, charge_type: i32, group: i32) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let module_data = sde.types.get(module_type).expect("real launcher");
    assert_eq!((module_data.category_id, module_data.group_id, module_data.published), (Some(CATEGORY_MODULE), Some(group), Some(true)));
    assert_eq!(sde.types.get(charge_type).unwrap().category_id, Some(CATEGORY_CHARGE));
    assert_eq!(sde.types.get(PHOENIX).unwrap().category_id, Some(CATEGORY_SHIP));
    assert!(combat::targeting_charges::compatible_charge(&sde, module_type, charge_type));
    assert!(module_data.effects().iter().any(|row| row.effect_id == EFFECT_USE_MISSILES));
    let overload = module_data.effects().iter().find_map(|row| sde.dogma.effect(row.effect_id)
        .filter(|effect| effect.effect_category == Some(OVERLOAD_CATEGORY)).map(|_| row.effect_id)).expect("real overload effect");
    assert!(module_data.attribute(REQUIRED_THERMODYNAMICS).is_some_and(|level| level > 0.0));
    let duration_attr = sde.dogma.effect(EFFECT_USE_MISSILES).unwrap().duration_attribute_id.unwrap();
    let system = sde.map.systems().find(|row| row.security.is_some_and(|security| security <= 0.0)
        && sde.map.celestials(row.solar_system_id).any(|c| c.x.is_some() && c.y.is_some() && c.z.is_some()))
        .expect("real null security arena").solar_system_id;
    let rows = create_ship(&db, PHOENIX, ShipLocation::Space { system }, &[
        ShipItemSpec { type_id: module_type, flag_id: FLAG_HI_SLOT_FIRST, quantity: 1, singleton: true, online: true,
            attributes: &[(duration_attr, 2_000.0)] },
        ShipItemSpec { type_id: charge_type, flag_id: FLAG_CARGO, quantity: 3, singleton: false, online: false, attributes: &[] },
    ]).await.unwrap();
    let victim_rows = create_ship(&db, PHOENIX, ShipLocation::Space { system }, &[]).await.unwrap();
    let (ship, owner, module, victim) = (rows.ship, rows.character, rows.module(), victim_rows.ship);
    let (mut client, _peer) = crate::services::tests::client_with_sde(db.clone(), owner, sde.clone()).await;
    client.login.user_id = rows.account;
    client.session.apply(vec![("userid", Value::Int(rows.account)), ("shipid", Value::Int(ship)),
        ("corpid", Value::Int(1)), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
    let world = client.world.clone();
    let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
    client.notify_tx = tx.clone();
    world.register_pilot(owner, tx);
    world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&client.session));
    let result = crate::tests::catch_scenario(async {
        let skills = [PHOENIX, module_type, charge_type].into_iter()
            .flat_map(|ty| infinity_social::skills::requirements::requirements(&sde, ty))
            .fold(std::collections::BTreeMap::new(), |mut all, (skill, level)| {
                all.entry(skill).and_modify(|old: &mut i32| *old = (*old).max(level)).or_insert(level); all
            });
        crate::services::skills::gm::apply(&mut client, owner,
            infinity_social::skills::gm::Change::Set(skills.into_iter().collect())).await.unwrap();
        let mut natural = Fit::load(&db, sde.clone(), owner, ship).await.unwrap();
        let fitted = infinity_storage::dao::items::fit::modules(&db, ship).await.unwrap();
        fitting::validate_fit_loaded(&natural, &sde, &fitted, module).expect("natural hull slots, skills and restrictions");
        fitting::validate_online_loaded(&mut natural, &sde, &fitted, module).expect("natural hull CPU and power");
        // A one-slot thermal chamber makes the real injury roll deterministic:
        // online/total slots is one and incoming heat saturates the rack. Neither
        // fitting resources, damage, loaded payment nor native flight are faked.
        for (attr, value) in [(ATTR_LOW_SLOTS, 0.0), (ATTR_MED_SLOTS, 0.0), (ATTR_HI_SLOTS, 1.0), (ATTR_RIG_SLOTS, 0.0), (heat::GENERATION, 1e6)] {
            infinity_storage::dao::items::dogma::set_override(&db, ship, attr, value).await.unwrap();
        }
        infinity_storage::dao::items::dogma::set_override(&db, module, heat::ABSORPTION, 1.0).await.unwrap();
        let x = crate::services::tests::fixture::space_arena_x(&sde, system);
        fixture::position(&db, ship, system, [x, 0.0, 0.0]).await.unwrap();
        fixture::position(&db, victim, system, [x + 5_000.0, 0.0, 0.0]).await.unwrap();
        fixture::admit(&db, &world, system, fixture::ball(ship, PHOENIX, owner, Some(owner), x)).await;
        fixture::admit(&db, &world, system, fixture::ball(victim, PHOENIX, victim_rows.character, None, x + 5_000.0)).await;
        crate::services::crimewatch::control::set_safety(&db, &world, owner,
            crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
        crate::services::tests::fixture::bind_cold(&world, system, PHOENIX,
            &[(owner, ship), (victim_rows.character, victim)]).await;
        let overload_args = [Value::Int(module), Value::Int(i64::from(overload))];
        let refused = fixture::dogma_call(&mut client, "Overload", &overload_args).await;
        assert!(matches!(refused, Err(CallError::User { msg, dict })
            if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY
                && dict == vec![("notify".into(), Value::unicode(infinity_core::messages::heat::THERMODYNAMICS_REQUIRED))]),
            "untrained overload must fail the actual Thermodynamics gate");
        assert!(!heat::overloaded_modules().contains(&module));
        fixture::dogma_call(&mut client, "AddTarget", &[Value::Int(victim)]).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(40), async {
            while !combat::targeting_charges::targets_of(owner).contains(&victim) { assert!(world.after(system, 100).await); }
        }).await.expect("public target lock");
        let name = fixture::effect_name(&sde, EFFECT_USE_MISSILES);
        let activate = [Value::Int(module), Value::str(&name), Value::Int(victim), Value::Int(100)];
        assert!(matches!(fixture::dogma_call(&mut client, "Activate", &activate).await,
            Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_NO_CHARGES),
            "empty launcher refuses without a shot");
        assert!(world.with(system, move |s| s.balls().all(|b| b.mode != crate::space::MODE_MISSILE)).await.unwrap());
        combat::targeting_charges::load_ammo_core(&mut client, ship, vec![module], vec![rows.items[1]], Some(ship)).await.expect("actual inventory reload");
        let marker = { combat::state().reloading.get(&module).copied() };
        if let Some(marker) = marker {
            let deadline = infinity_core::time::unix_ms_from_filetime_ceil(marker);
            let now = world.with(system, |s| s.now_ms()).await.unwrap();
            assert!(world.after(system, deadline.saturating_sub(now).max(0) as u64).await);
            combat::targeting_charges::tests::wait_marker(module, marker).await;
        }
        let loaded = world.with(system, move |s| s.loaded_effective(ship, module)).await.flatten().unwrap();
        assert_eq!((loaded.1, loaded.2, loaded.3), (charge_type, 3, false));
        let no_target = [Value::Int(module), Value::str(&name), Value::None, Value::Int(1)];
        assert!(matches!(fixture::dogma_call(&mut client, "Activate", &no_target).await, Err(CallError::User { .. })), "loaded launcher still requires a target");
        assert_eq!(world.with(system, move |s| s.loaded_effective(ship, module).unwrap().2).await, Some(3), "refused activation spends nothing");
        crate::services::skills::gm::apply(&mut client, owner,
            infinity_social::skills::gm::Change::Set(vec![(THERMODYNAMICS, 1)])).await.unwrap();
        let cold = Fit::load_in_space(&db, &world, system, owner, ship).await.unwrap();
        let cold_duration = cold.dogma.value(Key::Module(module), duration_attr);
        fixture::dogma_call(&mut client, "Overload", &overload_args).await.expect("trained overload");
        let hot = Fit::load_in_space(&db, &world, system, owner, ship).await.unwrap();
        assert!(hot.dogma.value(Key::Module(module), duration_attr) < cold_duration, "real overload rate modifier");
        let expected_injury = hot.dogma.value(Key::Module(module), heat::HEAT_DAMAGE);
        assert!(expected_injury > 0.0 && expected_injury < hot.dogma.value(Key::Module(module), ATTR_STRUCTURE_HP));
        let velocity = hot.dogma.value(Key::Charge(module), ATTR_MAX_VELOCITY);
        let lifetime = hot.dogma.value(Key::Charge(module), ATTR_EXPLOSION_DELAY);
        let gap = velocity * 4.0;
        assert!(velocity > 0.0 && lifetime > 5_000.0 && gap < hot.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE));
        world.with(system, move |s| s.command(victim, move |ball, _, _| {
            ball.pos = [x + gap, 0.0, 0.0]; ball.old_pos = ball.pos; vec![]
        })).await.unwrap();
        assert!(world.after(system, 1_100).await);
        let raw = combat::ATTR_DAMAGE.map(|attr| hot.dogma.value(Key::Charge(module), attr)
            * hot.dogma.value(Key::Char, ATTR_MISSILE_DAMAGE_MULTIPLIER).max(0.0));
        let (before, stats, signature) = world.with(system, move |s| {
            let condition = s.combat_condition_snapshot(victim).unwrap();
            (s.ship_condition(victim).unwrap(), condition.single().unwrap().stats.clone(),
                crate::services::effects::weapons::target_signature(s.sde().unwrap(), s.ball(victim).unwrap()))
        }).await.unwrap();
        let factor = crate::services::effects::weapons::missile_applied(signature, 0.0,
            hot.dogma.value(Key::Charge(module), ATTR_AOE_CLOUD_SIZE), hot.dogma.value(Key::Charge(module), ATTR_AOE_VELOCITY),
            hot.dogma.value(Key::Charge(module), ATTR_AOE_DAMAGE_REDUCTION_FACTOR));
        let expected: f64 = raw.iter().zip(stats.resonance[0]).map(|(raw, resonance)| raw * factor * resonance).sum();
        assert!(expected > 0.0 && expected < before.0 * 0.5, "positive nonlethal real missile payload");
        fixture::dogma_call(&mut client, "Activate", &activate).await.expect("public overheated firing");
        let flight = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if let Some(id) = world.with(system, move |s| s.balls().find(|b| b.type_id == charge_type
                    && b.mode == crate::space::MODE_MISSILE).map(|b| b.id)).await.flatten() { break id; }
                assert!(world.after(system, 100).await);
            }
        }).await.expect("native flight launched");
        let paid = world.with(system, move |s| s.loaded_effective(ship, module)).await.flatten().unwrap();
        assert_eq!((paid.1, paid.2), (charge_type, 2), "one actual launch debits one missile");
        fixture::dogma_call(&mut client, "Deactivate", &[Value::Int(module), Value::str(&name)]).await.expect("public stop");
        assert!(world.with(system, move |s| s.ball(flight).is_some()).await.unwrap(), "paid projectile survives source stop");
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                let active = { combat::state().active.contains_key(&module) };
                if !active && resident_module_condition(&world, system, ship, module).await
                    .is_some_and(|(damage, _, _)| damage == expected_injury) { break; }
                assert!(world.after(system, 100).await);
            }
        }).await.expect("stopped cycle settles real module heat injury");
        fixture::dogma_call(&mut client, "StopOverload", &overload_args).await.unwrap();
        assert!(!heat::overloaded_modules().contains(&module));
        let stopped = heat::ship_state(&world, system, ship).await.unwrap().into_iter().find(|rack| rack.heat_id == ATTR_HEAT_HI).unwrap();
        assert_eq!(stopped.incoming, 0.0);
        assert!(stopped.heat > 0.0);
        assert!(world.after(system, 1_100).await);
        let cooled = heat::ship_state(&world, system, ship).await.unwrap().into_iter().find(|rack| rack.heat_id == ATTR_HEAT_HI).unwrap();
        assert!(cooled.heat < stopped.heat && cooled.incoming == 0.0, "stopped source cools instead of accumulating heat");
        let dealt = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            'impact: loop {
                while let Ok((event, args)) = notices.try_recv() {
                    if event != "OnDamageMessage" { continue; }
                    let payload = &args[0];
                    if infinity_service::values::value_field(payload, "target") == Some(&Value::Int(victim)) {
                        assert_eq!(infinity_service::values::value_field(payload, "weapon"), Some(&Value::Int(i64::from(module_type))));
                        break 'impact infinity_service::values::value_field(payload, "damage").and_then(Value::as_float).expect("real damage report");
                    }
                }
                assert!(world.after(system, 100).await);
            }
        }).await.expect("native missile impact");
        assert!((dealt - expected).abs() <= expected * 1e-6 + 1e-8, "native impact {dealt} matches fitted payload {expected}");
        assert!(world.with(system, move |s| s.ball(flight).is_none()).await.unwrap());
        let after = world.with(system, move |s| s.ship_condition(victim)).await.flatten().unwrap();
        // Shield recharge can run between the native impact and this read.
        // The report proves the exact application; the condition proves it
        // really landed, rather than merely emitting a notification.
        assert!(before.0 - after.0 > expected * 0.95 && before.0 - after.0 <= expected);
        assert_eq!((after.1, after.2), (before.1, before.2), "armor and hull untouched");
        world.flush_positions().await.unwrap();
        let durable = infinity_storage::dao::items::charges::loaded(&db, ship, FLAG_HI_SLOT_FIRST).await.unwrap().unwrap();
        assert_eq!((durable.type_id, durable.quantity), (charge_type, 2));
        let cargo: i64 = db.query_one("SELECT COALESCE(SUM(quantity),0)::bigint AS quantity FROM game.items WHERE item_id=$1", &[&rows.items[1]]).await.unwrap().get("quantity");
        assert_eq!(cargo + durable.quantity, 2, "exactly one of the three real missiles was consumed");
        let durable_fit = Fit::load(&db, sde.clone(), owner, ship).await.unwrap();
        assert_eq!(durable_fit.dogma.value(Key::Module(module), ATTR_HULL_DAMAGE), expected_injury, "one real thermal injury shares the ordinary checkpoint");
        assert!(world.after(system, 2_000).await);
        assert_eq!(world.with(system, move |s| s.loaded_effective(ship, module).unwrap().2).await, Some(2), "stop prevents another debit");
        while let Ok((event, args)) = notices.try_recv() {
            if event == "OnDamageMessage" {
                assert_ne!(infinity_service::values::value_field(&args[0], "target"), Some(&Value::Int(victim)), "stopped launcher has no successor impact");
            }
        }
    }).await;
    heat::clear_character(owner);
    combat::reset(&client);
    let _ = world.after(system, 2_100).await;
    cleanup_ship(&db, Some(&world), victim_rows).await.unwrap();
    cleanup_ship(&db, Some(&world), rows).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
