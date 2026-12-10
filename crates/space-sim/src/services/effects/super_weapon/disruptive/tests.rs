//! Real point activation, fitted source refusals and beam-hit consumers.
use crate::services::effects::tests::fixture::{self as fx, InSpace};
use crate::services::{fit::{Fit}}; use infinity_service::call::{Call, CallError, CallResult};
use infinity_dogma::Key;
use crate::services::tests::fixture::ShipItemSpec;
use infinity_core::{consts::{dogma::*, FLAG_CARGO, FLAG_HI_SLOT_FIRST}, messages};
use infinity_core::consts::dogma::disruptive_lance::*;
use marshal::Value;
use std::sync::Arc;

async fn call(space: &mut InSpace, service: &str, method: &str, args: &[Value]) -> CallResult {
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service, method, args, kwargs: &kwargs, bound: false, bind_params: None };
    match service {
        "superWeaponMgr" => crate::services::super_weapon::dispatch(&mut space.client, &call).await.unwrap(),
        "beyonce" => crate::services::ship::dispatch(&mut space.client, &call).await.unwrap(),
        _ => unreachable!(),
    }
}

fn published(sde: &infinity_sde::Sde, effect: i32) -> i32 {
    sde.types.iter().find(|ty| ty.published == Some(true)
        && ty.effects().iter().any(|row| row.effect_id == effect)).expect("published module").type_id
}

async fn rig() -> (crate::db::Db, Arc<infinity_sde::Sde>, InSpace) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let lance = published(&sde, EFFECT_DEBUFF_LANCE);
    let siege = published(&sde, EFFECT_SIEGE);
    let cloak = published(&sde, EFFECT_CLOAKING);
    let system = sde.map.systems().find(|system| system.security.is_some_and(|security| security > 0.0 && security < 0.45)
        && sde.map.stations().any(|station| station.solar_system_id == Some(system.solar_system_id))
        && sde.map.celestials(system.solar_system_id).any(|ball| sde.map.stargate(ball.item_id).and_then(|gate| gate.dest_stargate_id).is_some()))
        .expect("low-security system with station and gate").solar_system_id;
    let fuel = |type_id| sde.types.attribute(type_id, ATTR_CONSUMPTION_TYPE).expect("module fuel") as i32;
    let siege_duration = sde.dogma.effect(EFFECT_SIEGE).unwrap().duration_attribute_id.unwrap();
    let lance_duration = sde.dogma.effect(EFFECT_DEBUFF_LANCE).unwrap().duration_attribute_id.unwrap();
    let extra = [
        ShipItemSpec { type_id: siege, flag_id: FLAG_HI_SLOT_FIRST + 1, quantity: 1, singleton: true, online: true, attributes: &[(siege_duration, 30_000.0)] },
        ShipItemSpec { type_id: cloak, flag_id: FLAG_HI_SLOT_FIRST + 2, quantity: 1, singleton: true, online: true, attributes: &[] },
        ShipItemSpec { type_id: fuel(lance), flag_id: FLAG_CARGO, quantity: 100_000, singleton: false, online: false, attributes: &[] },
        ShipItemSpec { type_id: fuel(siege), flag_id: FLAG_CARGO, quantity: 100_000, singleton: false, online: false, attributes: &[] },
    ];
    let attrs = [
        (lance_duration, 4_000.0),
        (ATTR_DOOMSDAY_WARNING_DURATION, 500.0), (ATTR_DOOMSDAY_DAMAGE_DURATION, 1_200.0),
        (ATTR_DOOMSDAY_DAMAGE_CYCLE_TIME, 1_000.0), (ATTR_DOOMSDAY_APPLIED_DBUFF_DURATION, 15_000.0),
        (ATTR_REACTIVATION_DELAY, 0.0),
        (ATTR_DOOMSDAY_IMMOBILITY_DURATION, 0.0), (ATTR_DOOMSDAY_NO_JUMP_OR_CLOAK_DURATION, 0.0),
        (ATTR_DOOMSDAY_DAMAGE_RADIUS, 1_000.0), (ATTR_MAX_RANGE, 100_000.0),
        (ATTR_EM_DAMAGE, 100.0), (ATTR_THERMAL_DAMAGE, 100.0), (ATTR_KINETIC_DAMAGE, 100.0), (ATTR_EXPLOSIVE_DAMAGE, 100.0),
        (ATTR_SIGNATURE_RADIUS, 1.0),
        (ATTR_DOOMSDAY_ENERGY_NEUT_AMOUNT, 10.0), (ATTR_DOOMSDAY_ENERGY_NEUT_RADIUS, 10_000.0),
    ];
    let space = fx::in_space(&db, &sde, lance, EFFECT_DEBUFF_LANCE, &attrs, &extra, Some(system), None).await;
    bind_law(&space).await;
    crate::services::crimewatch::control::set_safety(&db, &space.client.world, space.fixture.character,
        crate::services::crimewatch::control::SafetyLevel::None).await.unwrap();
    (db, sde, space)
}

/// Complete the cold legal admission just as the shared player-damage
/// fixtures do; a fitting/condition install alone carries no law inputs.
async fn bind_law(space: &InSpace) {
    let ship = space.fixture.ship;
    let hull = space.client.world.with(space.system, move |s| s.ball(ship).unwrap().type_id).await.unwrap();
    crate::services::tests::fixture::bind_cold(&space.client.world, space.system, hull,
        &[(space.fixture.character, ship)]).await;
}

async fn fire(space: &mut InSpace) -> CallResult {
    let ship = space.fixture.ship;
    let point = space.client.world.with(space.system, move |s| {
        let mut point = s.sample_position(ship).unwrap(); point[0] += 10_000.0; point
    }).await.unwrap();
    let args = [Value::Int(space.module), Value::Int(i64::from(EFFECT_DEBUFF_LANCE)),
        Value::tuple(point.into_iter().map(Value::Float).collect::<Vec<_>>())];
    call(space, "superWeaponMgr", "ActivateSinglePointTargetedModule", &args).await
}

async fn siege(space: &mut InSpace, sde: &infinity_sde::Sde) {
    let module = space.fixture.items[1];
    let name = fx::effect_name(sde, EFFECT_SIEGE);
    fx::dogma_call(&mut space.client, "Activate", &[Value::Int(module), Value::str(name), Value::None, Value::Int(0)]).await.unwrap();
    for _ in 0..50 {
        let ship = space.fixture.ship;
        if space.client.world.with(space.system, move |s| crate::services::effects::active_cycle::siege_running(s, ship)).await.unwrap() { return; }
        assert!(space.client.world.after(space.system, 100).await);
    }
    panic!("siege did not start");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn fitted_lance_denies_cloak_and_requires_running_siege_before_spending() {
    let (db, sde, mut space) = rig().await;
    let result = crate::tests::catch_scenario(async {
        let ship = space.fixture.ship;
        let stack = space.fixture.items[3];
        let fuel_before = quantity(&db, stack).await;
        // Online but not cycling siege is not sufficient.
        let refused = fire(&mut space).await;
        assert!(matches!(refused, Err(CallError::User { dict, .. })
            if dict.iter().any(|(_, value)| value == &Value::unicode(messages::super_weapon::ACTIVE_SIEGE_REQUIRED))));
        let cloak = space.fixture.items[2];
        let name = fx::effect_name(&sde, EFFECT_CLOAKING);
        assert!(fx::dogma_call(&mut space.client, "Activate", &[Value::Int(cloak), Value::str(name), Value::None, Value::Int(0)]).await.is_err());
        assert!(!space.client.world.with(space.system, move |s| s.has_module_cloak(ship)).await.unwrap());
        let highsec = sde.map.systems().find(|system| infinity_service::security::highsec_system(&sde, system.solar_system_id)).unwrap().solar_system_id;
        let system = space.system;
        space.client.session.apply(vec![("solarsystemid", Value::Int(highsec))]);
        assert!(fire(&mut space).await.is_err(), "high-security activation must refuse");
        space.client.session.apply(vec![("solarsystemid", Value::Int(system))]);
        let fuel_after = quantity(&db, stack).await;
        assert_eq!(fuel_after, fuel_before, "refused activations consume no fuel");
    }).await;
    fx::teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

use super::super::tests::move_to;

/// Accepted remote repair without a dogma resistance selector exercises the
/// common incoming authority also used by NPC and drone repair effects.
async fn unselected_repair(space: &InSpace, target: i64) {
    let (source, module) = (space.fixture.ship, space.module);
    space.client.world.with(space.system, move |s| {
        let facts = s.prepare_combat_source(source, Some(module), Some(i64::from(EFFECT_REMOTE_ARMOR_REPAIRER)), None,
            infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
            move |s| s.contains(source)).unwrap();
        assert!(crate::services::combat::damage::repair_target_in_system(s, target, 1, 20.0, None,
            crate::space::combat::RepairSource::Remote(facts)).unwrap().is_some());
    }).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn lowsec_lance_hit_blocks_travel_halves_remote_repair_and_expires() {
    tracing_subscriber::fmt().with_max_level(tracing::Level::WARN).with_test_writer()
        .try_init().expect("diagnostic tracing subscriber");
    use crate::services::combat::tests::remote_repair_db::{condition, set_locked_target};
    let (db, sde, mut source) = rig().await;
    let remote = published(&sde, EFFECT_REMOTE_ARMOR_REPAIRER);
    let world = source.client.world.clone();
    let system = source.system;
    let repair_duration = sde.dogma.effect(EFFECT_REMOTE_ARMOR_REPAIRER).unwrap().duration_attribute_id.unwrap();
    let attrs = [(repair_duration, 500.0), (ATTR_ARMOR_DAMAGE_AMOUNT, 20.0), (ATTR_MAX_RANGE, 100_000.0)];
    let mut victim = fx::in_space(&db, &sde, remote, EFFECT_REMOTE_ARMOR_REPAIRER, &attrs, &[], Some(system), Some(&world)).await;
    let mut healer = fx::in_space(&db, &sde, remote, EFFECT_REMOTE_ARMOR_REPAIRER, &attrs, &[], Some(system), Some(&world)).await;
    bind_law(&victim).await;
    bind_law(&healer).await;
    crate::services::crimewatch::control::set_safety(&db, &world, healer.fixture.character,
        crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let (ship, target) = (source.fixture.ship, victim.fixture.ship);
        fx::gm_value(&mut victim.client, target, ATTR_ARMOR_HP, 10_000.0).await;
        // Keep the small fitted neutralizer debit observable after the pulse window.
        fx::gm_value(&mut victim.client, target, ATTR_RECHARGE_RATE, 1e15).await;
        // The GM damage authority preserves the admitted ship's legal inputs
        // and combat clock. Keep shields full so pre-shot recharge cannot
        // obscure a real hit while armor has room for the repair consumer.
        crate::services::combat::groups_health::set_damage(&victim.client, system, target,
            victim.fixture.character, [false, true, false], 0.5).await.unwrap();
        let origin = world.with(system, move |s| s.sample_position(ship).unwrap()).await.unwrap();
        move_to(&victim, crate::space::add(origin, [1_000.0, 0.0, 0.0])).await;
        move_to(&healer, crate::space::add(origin, [1_000.0, 5_000.0, 0.0])).await;
        let before = condition(&world, system, target).await;
        let cap_before = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, target).await.unwrap().unwrap();
        siege(&mut source, &sde).await;
        crate::services::crimewatch::control::set_safety(&db, &world, source.fixture.character,
            crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
        let stack = source.fixture.items[3];
        let protected_fuel = quantity(&db, stack).await;
        fire(&mut source).await.unwrap();
        assert!(world.after(system, 2_000).await);
        assert_eq!(quantity(&db, stack).await, protected_fuel, "safety refusal must precede fuel payment");
        assert!(std::iter::from_fn(|| source.rx.try_recv().ok()).any(|(name, args)|
            name == "OnRemoteMessage" && args.get(1).and_then(|value| value.get("notify"))
                == Some(&Value::unicode(messages::crimewatch::SAFETY_PREVENTS_ACTION))));
        crate::services::crimewatch::control::set_safety(&db, &world, source.fixture.character,
            crate::services::crimewatch::control::SafetyLevel::None).await.unwrap();
        let fuel_before = quantity(&db, stack).await;
        let source_fit = Fit::load_in_space(&db, &world, system, source.fixture.character, ship).await.unwrap();
        let fuel_units = source_fit.dogma.value(Key::Module(source.module), ATTR_CONSUMPTION_QUANTITY).ceil() as i64;
        fire(&mut source).await.unwrap();
        assert!(world.after(system, 2_500).await);
        assert_eq!(quantity(&db, stack).await, fuel_before - fuel_units,
            "accepted one-shot activation pays its fitted fuel requirement once");
        let hit = condition(&world, system, target).await;
        let cap_after = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, target).await.unwrap().unwrap();
        let raw = crate::services::combat::ATTR_DAMAGE.map(|attribute| source_fit.dogma.value(Key::Module(source.module), attribute));
        let operands = [ATTR_SIGNATURE_RADIUS, ATTR_MAX_RANGE, ATTR_DOOMSDAY_DAMAGE_RADIUS,
            ATTR_DOOMSDAY_WARNING_DURATION, ATTR_DOOMSDAY_DAMAGE_DURATION, ATTR_DOOMSDAY_DAMAGE_CYCLE_TIME]
            .map(|attribute| source_fit.dogma.value(Key::Module(source.module), attribute));
        let master = source.module;
        let scene = world.with(system, move |s| {
            let generation = {
                let state = crate::services::combat::state();
                state.active.get(&master).map(|active| (
                    active.char_id, active.forced_inactive, active.stop.load(std::sync::atomic::Ordering::Relaxed),
                    state.activation_generation.get(&master).is_some_and(|current| Arc::ptr_eq(current, &active.stop)),
                ))
            };
            (s.sample_position(ship), s.sample_position(target),
                s.combat_membership_generation(ship), s.combat_membership_generation(target), generation,
                s.is_damage_immune(target), s.ball(target).map(|ball| (ball.type_id, ball.signature_radius)),
                s.runtime_collection_state(infinity_dogma::runtime::RuntimeReceiverKey::Ship(target)))
        }).await.unwrap();
        let observed = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>|
            std::iter::from_fn(|| rx.try_recv().ok())
                .filter(|(name, _)| matches!(name.as_str(), "OnDamageMessage" | "OnRemoteMessage" | "OnEffectMessage"))
                .collect::<Vec<_>>();
        let source_events = observed(&mut source.rx);
        let victim_events = observed(&mut victim.rx);
        assert!(hit.now.iter().sum::<f64>() < before.now.iter().sum::<f64>(),
            "beam must actually deal damage; before={:?} after={:?} max={:?} resonance={:?} shield_tau={} raw={raw:?} operands(sig/range/radius/warning/window/cycle)={operands:?} scene(source/target/source_membership/target_membership/activation_owner_forced_stop_current/immune/type_signature/dbuffs)={scene:?} capacitor_before={} capacitor_after={} source_events={source_events:?} victim_events={victim_events:?}",
            before.now, hit.now, before.stats.max, before.stats.resonance, before.stats.shield_tau_ms,
            cap_before.level, cap_after.level);
        let neut = [ATTR_DOOMSDAY_ENERGY_NEUT_AMOUNT, ATTR_DOOMSDAY_ENERGY_NEUT_RADIUS,
            ATTR_DOOMSDAY_ENERGY_NEUT_SIGNATURE_RADIUS, ATTR_DOOMSDAY_ENERGY_NEUT_RESISTANCE_ID]
            .map(|attribute| source_fit.dogma.value(Key::Module(source.module), attribute));
        let resistance_id = neut[3] as i32;
        let (target_resonance, guard_valid) = world.with(system, move |s| {
            let resonance = s.with_combat_fit(target, |fit, key, _|
                if resistance_id > 0 { fit.dogma.value(key, resistance_id) } else { 1.0 });
            let activation = crate::services::combat::state().active.get(&master)
                .map(|active| (active.char_id, active.stop.clone()));
            let valid = activation.is_some_and(|(character, generation)|
                crate::services::combat::groups_health::NpcCapacitorGuard::SuperWeapon {
                    source: ship, character, module: master, generation,
                }.valid(s));
            (resonance, valid)
        }).await.unwrap();
        assert!(cap_after.level < cap_before.level,
            "warmup neutralization must reach the victim: before={} after={} fitted(amount/radius/signature/resistance_id)={neut:?} target_resonance={target_resonance:?} guard_valid={guard_valid} scene={scene:?} source_events={source_events:?} victim_events={victim_events:?}",
            cap_before.level, cap_after.level);
        let identity = infinity_service::identity::Identity::from_session(&victim.client.session);
        assert!(crate::services::ship::warp_to(&identity, &db, &world, Some(system),
            crate::space::system::warp::WarpDestination::Exact(crate::space::add(origin, [1e9, 0.0, 0.0])), None).await.is_err());
        let name = fx::effect_name(&sde, EFFECT_REMOTE_ARMOR_REPAIRER);
        set_locked_target(healer.fixture.character, target, true);
        let repair_fit = Fit::load_in_space(&db, &world, system, healer.fixture.character, healer.fixture.ship).await.unwrap();
        let effect_selector = sde.dogma.effect(EFFECT_REMOTE_ARMOR_REPAIRER).unwrap().resistance_attribute_id;
        let module_selector = repair_fit.dogma.value(Key::Module(healer.module), ATTR_REMOTE_RESISTANCE_ID);
        eprintln!("real remote repair module={remote} effect_resistance={effect_selector:?} module_remote_resistance_id={module_selector}");
        let amount = repair_fit.dogma.value(Key::Module(healer.module), ATTR_ARMOR_DAMAGE_AMOUNT);
        let args = [Value::Int(healer.module), Value::str(name), Value::Int(target), Value::Int(0)];
        let old = condition(&world, system, target).await.now[1];
        fx::dogma_call(&mut healer.client, "Activate", &args).await.unwrap();
        assert!(world.after(system, 1_500).await);
        assert!((condition(&world, system, target).await.now[1] - old - amount * 0.5).abs() < 1e-6,
            "incoming remote repair must be halved exactly once");
        let old = condition(&world, system, target).await.now[1];
        unselected_repair(&healer, target).await;
        assert!((condition(&world, system, target).await.now[1] - old - 10.0).abs() < 1e-6);
        let station = sde.map.stations().find(|station| station.solar_system_id == Some(system)).unwrap().station_id;
        let station_point = world.with(system, move |s| {
            let b = s.sampled_ball(station).unwrap(); crate::space::add(b.pos, [f64::from(b.radius) + 100.0, 0.0, 0.0])
        }).await.unwrap();
        move_to(&victim, station_point).await;
        assert!(matches!(call(&mut victim, "beyonce", "CmdDock", &[Value::Int(station)]).await,
            Err(CallError::User { msg, .. }) if msg == messages::MSG_DOCKING_REQUEST_DENIED));
        let gate = sde.map.celestials(system).find_map(|ball| sde.map.stargate(ball.item_id))
            .filter(|gate| gate.dest_stargate_id.is_some()).unwrap();
        let (from, to) = (gate.stargate_id, gate.dest_stargate_id.unwrap());
        let gate_point = world.with(system, move |s| {
            let b = s.sampled_ball(from).unwrap(); crate::space::add(b.pos, [f64::from(b.radius) + 100.0, 0.0, 0.0])
        }).await.unwrap();
        move_to(&victim, gate_point).await;
        assert!(matches!(call(&mut victim, "beyonce", "CmdStargateJump", &[Value::Int(from), Value::Int(to)]).await,
            Err(CallError::User { msg, .. }) if msg == messages::MSG_GATE_SCRAMBLED));
        assert!(world.after(system, 16_000).await);
        // Expiry restores the same real repair consumer, without refitting.
        move_to(&victim, crate::space::add(origin, [1_000.0, 0.0, 0.0])).await;
        set_locked_target(healer.fixture.character, target, true);
        let old = condition(&world, system, target).await.now[1];
        fx::dogma_call(&mut healer.client, "Activate", &args).await.unwrap();
        assert!(world.after(system, 1_500).await);
        assert!((condition(&world, system, target).await.now[1] - old - amount).abs() < 1e-6);
        let old = condition(&world, system, target).await.now[1];
        unselected_repair(&healer, target).await;
        assert!((condition(&world, system, target).await.now[1] - old - 20.0).abs() < 1e-6);
        assert!(crate::services::ship::warp_to(&identity, &db, &world, Some(system),
            crate::space::system::warp::WarpDestination::Exact(crate::space::add(origin, [1e9, 0.0, 0.0])), None).await.is_ok());
    }).await;
    fx::teardown(&db, healer).await;
    fx::teardown(&db, victim).await;
    fx::teardown(&db, source).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn capacitor_refusal_spends_no_fuel_and_zero_damage_hit_refreshes_travel_lock() {
    let (db, sde, mut source) = rig().await;
    let remote = published(&sde, EFFECT_REMOTE_ARMOR_REPAIRER);
    let world = source.client.world.clone();
    let system = source.system;
    let victim = fx::in_space(&db, &sde, remote, EFFECT_REMOTE_ARMOR_REPAIRER, &[], &[], Some(system), Some(&world)).await;
    bind_law(&victim).await;
    let result = crate::tests::catch_scenario(async {
        let (ship, module) = (source.fixture.ship, source.module);
        let origin = world.with(system, move |s| s.sample_position(ship).unwrap()).await.unwrap();
        move_to(&victim, crate::space::add(origin, [1_000.0, 0.0, 0.0])).await;
        siege(&mut source, &sde).await;
        let discharge = sde.dogma.effect(EFFECT_DEBUFF_LANCE).unwrap().discharge_attribute_id.unwrap_or(ATTR_CAPACITOR_NEED);
        let fit = Fit::load_in_space(&db, &world, system, source.fixture.character, ship).await.unwrap();
        let need = fit.dogma.value(Key::Module(module), discharge);
        fx::gm_value(&mut source.client, module, discharge, 1e12).await;
        let stack = source.fixture.items[3];
        let before = quantity(&db, stack).await;
        fire(&mut source).await.unwrap();
        assert!(world.after(system, 2_000).await);
        assert!(std::iter::from_fn(|| source.rx.try_recv().ok()).any(|(name, args)|
            name == "OnEffectMessage" && args.first() == Some(&Value::str("NotEnoughCharge"))));
        let after = quantity(&db, stack).await;
        assert_eq!(before, after, "capacitor refusal must not consume fuel");
        fx::gm_value(&mut source.client, module, discharge, need).await;
        for attribute in crate::services::combat::ATTR_DAMAGE {
            fx::gm_value(&mut source.client, module, attribute, 0.0).await;
        }
        fire(&mut source).await.unwrap();
        assert!(world.after(system, 4_500).await);
        let identity = infinity_service::identity::Identity::from_session(&victim.client.session);
        let destination = crate::space::system::warp::WarpDestination::Exact(crate::space::add(origin, [1e9, 0.0, 0.0]));
        assert!(crate::services::ship::warp_to(&identity, &db, &world, Some(system), destination, None).await.is_err(),
            "zero-damage beam must still disable warp");
        fx::gm_value(&mut source.client, module, ATTR_DOOMSDAY_APPLIED_DBUFF_DURATION, 25_000.0).await;
        fire(&mut source).await.unwrap();
        assert!(world.after(system, 17_000).await);
        assert!(crate::services::ship::warp_to(&identity, &db, &world, Some(system), destination, None).await.is_err(),
            "later lance hit must outlive the first deadline");
        assert!(world.after(system, 11_000).await);
        assert!(crate::services::ship::warp_to(&identity, &db, &world, Some(system), destination, None).await.is_ok());
    }).await;
    fx::teardown(&db, victim).await;
    fx::teardown(&db, source).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

async fn quantity(db: &crate::db::Db, item: i64) -> i64 {
    db.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get("quantity")
}
