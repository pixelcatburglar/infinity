//! Mutadaptive armor repairs through native cycle admission and resident fits.
use super::*;
use crate::services::combat::tests::remote_repair_db as remote;
use crate::services::effects::{behaviors::on_cycle_start, tests::fixture};
use crate::services::tests::fixture::{create_ship, cleanup_ship, ShipLocation};
use infinity_core::consts::{FLAG_FITTING_FIRST, dogma::{ATTR_ARMOR_DAMAGE_AMOUNT,
    EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER, remote_repair::*}};

fn activation(cx: &Ctx, f: remote::Fixture, module_type: i32) -> Cycle {
    let stop = Arc::new(AtomicBool::new(false));
    state().active.insert(f.module, ActiveModule { char_id: f.source, stop: stop.clone(), forced_inactive: false });
    state().activation_generation.insert(f.module, stop.clone());
    let effect = registry::resolve(cx.world.sde(), EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER).unwrap();
    Cycle { cx: cx.clone(), modules: vec![Module { id: f.module, type_id: module_type, flag: FLAG_FITTING_FIRST }],
        presented_effect: effect.id, effect, target: Some(f.victim), repeat: 100, stop: stop.clone(),
        owner: ActivationOwner { master: f.module, generation: stop, armed: true,
            combat_generations: vec![NativeCombatGeneration { module_id: f.module,
                generation: crate::space::targeting::next_generation(), sequence: 0 }],
            pending_combat: None, world: Arc::downgrade(&cx.world), system: cx.system_id },
        started: 0, charge_type: None, cycles: 0, duration_ms: 1000.0, nominal_start: 0,
        other: None, repair_amount: 0.0, illegal: false, source_membership: None, target_type: None,
        inputs: crate::services::effects::parameters::CycleInputs::default() }
}

async fn accepted(mut cycle: Cycle, expected_bonus: f64) -> Cycle {
    let cx = cycle.cx.clone();
    cycle = fixture::capture_cycle(cycle).await;
    let before = remote::condition(&cx.world, cx.system_id, cycle.target.unwrap()).await.now[1];
    assert_eq!(on_cycle_start(&cx, &mut cycle, false).await.unwrap(), CycleOutcome::Continue,
        "target {:?}, expected bonus {expected_bonus}", cycle.target);
    assert_eq!(remote::condition(&cx.world, cx.system_id, cycle.target.unwrap()).await.now[1], before,
        "armor lands at cycle end");
    let base = cycle.repair_amount;
    assert_eq!(on_cycle_end(&cx, &mut cycle).await.unwrap(), CycleOutcome::Continue);
    let after = remote::condition(&cx.world, cx.system_id, cycle.target.unwrap()).await.now[1];
    assert!((after - before - base * (1.0 + expected_bonus)).abs() < 1e-7,
        "accepted repair delta: {} expected {}", after - before, base * (1.0 + expected_bonus));
    assert!((cycle.inputs.members[0].spool_applied.unwrap() - expected_bonus).abs() < 1e-9);
    cycle.cycles += 1;
    cycle
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn accepted_repairs_ramp_to_cap_retarget_restart_and_membership_reset() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let (hull, module_type) = remote::mutadaptive_types(&sde);
    let system = sde.map.stations().find_map(|row| row.solar_system_id).unwrap();
    let f = remote::create(&db, hull, module_type, system).await.unwrap();
    let other = create_ship(&db, hull, ShipLocation::Space { system }, &[]).await.unwrap();
    infinity_storage::dao::items::dogma::set_override(&db, f.module, ATTR_ARMOR_DAMAGE_AMOUNT, 1.0).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), f.source).await;
    client.session.apply(vec![("shipid", Value::Int(f.ship)), ("solarsystemid", Value::Int(system)),
        ("solarsystemid2", Value::Int(system)), ("corpid", Value::Int(1))]);
    let world = client.world.clone();
    let required = [hull, module_type].into_iter().flat_map(|ty| infinity_social::skills::requirements::requirements(&sde, ty))
        .fold(std::collections::BTreeMap::new(), |mut skills, (skill, level)| {
            skills.entry(skill).and_modify(|old: &mut i32| *old = (*old).max(level)).or_insert(level); skills
        });
    crate::services::skills::gm::apply(&mut client, f.source,
        infinity_social::skills::gm::Change::Set(required.into_iter().collect())).await.unwrap();
    crate::services::crimewatch::control::set_safety(&db, &world, f.source,
        crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
    let (notifications, mut notices) = tokio::sync::mpsc::unbounded_channel();
    client.notify_tx = notifications;
    world.register_pilot(f.source, client.notify_tx.clone());
    let result = crate::tests::catch_scenario(async {
        for (ship, pilot) in [(f.ship, f.source), (f.victim, f.target), (other.ship, other.character)] {
            fixture::admit(&db, &world, system, remote::ball(ship, hull, pilot)).await;
            remote::install_half(&world, system, ship, Fit::load_in_space(&db, &world, system, pilot, ship).await.unwrap()).await;
        }
        remote::set_locked_target(f.source, f.victim, true);
        remote::set_locked_target(f.source, other.ship, true);
        let cx = Ctx { db: db.clone(), world: world.clone(), notify: client.notify_tx.clone(),
            char_id: f.source, ship_id: f.ship, system_id: system };
        let mut cycle = activation(&cx, f, module_type);
        let parameters = world.with(system, move |s| s.with_combat_fit(f.ship, |fit, _, _| (
            fit.dogma.value(Key::Module(f.module), ATTR_REPAIR_MULTIPLIER_BONUS_PER_CYCLE),
            fit.dogma.value(Key::Module(f.module), ATTR_REPAIR_MULTIPLIER_BONUS_MAX)))).await.flatten().unwrap();
        assert_eq!(parameters, (0.1, 1.5), "native module ramp");
        for round in 0..18 { cycle = accepted(cycle, (f64::from(round) * parameters.0).min(parameters.1)).await; }
        cycle.target = Some(other.ship);
        cycle = accepted(cycle, 0.0).await;
        cycle = accepted(cycle, 0.1).await;
        // Effective parameter changes clamp the existing bonus, rather than
        // patching the static capture with the accumulated runtime bonus.
        fixture::gm_value(&mut client, f.module, ATTR_REPAIR_MULTIPLIER_BONUS_PER_CYCLE, 0.3).await;
        fixture::gm_value(&mut client, f.module, ATTR_REPAIR_MULTIPLIER_BONUS_MAX, 0.15).await;
        cycle = accepted(cycle, 0.15).await;
        world.with(system, move |s| end::cycle_stop(s, cycle)).await.unwrap();
        let mut cycle = activation(&cx, f, module_type);
        world.with(system, move |s| assert!(s.set_condition_fraction(f.victim, 1.0))).await.unwrap();
        cycle = fixture::capture_cycle(cycle).await;
        let full = remote::condition(&world, system, f.victim).await.now[1];
        assert_eq!(on_cycle_start(&cx, &mut cycle, false).await.unwrap(), CycleOutcome::Continue);
        assert_eq!(on_cycle_end(&cx, &mut cycle).await.unwrap(), CycleOutcome::Continue);
        assert_eq!(remote::condition(&world, system, f.victim).await.now[1], full);
        assert_eq!(cycle.inputs.members[0].spool_applied, Some(0.0), "restart begins at base even for a valid zero-delta repair");
        world.with(system, move |s| assert!(s.set_condition_fraction(f.victim, 0.5))).await.unwrap();
        cycle = accepted(cycle, 0.15).await;
        // An incarnation replaced after capture cannot receive the old repair
        // or spend the old ramp. A fresh capture binds the successor at base.
        cycle = fixture::capture_cycle(cycle).await;
        assert_eq!(on_cycle_start(&cx, &mut cycle, false).await.unwrap(), CycleOutcome::Continue);
        world.remove_ball(system, f.victim).await;
        fixture::admit(&db, &world, system, remote::ball(f.victim, hull, f.target)).await;
        remote::install_half(&world, system, f.victim, Fit::load_in_space(&db, &world, system, f.target, f.victim).await.unwrap()).await;
        let before = remote::condition(&world, system, f.victim).await.now[1];
        assert!(matches!(on_cycle_end(&cx, &mut cycle).await.unwrap(), CycleOutcome::Stop(_)));
        assert_eq!(remote::condition(&world, system, f.victim).await.now[1], before);
        remote::set_locked_target(f.source, f.victim, true);
        cycle = accepted(cycle, 0.0).await;
        cycle = fixture::capture_cycle(cycle).await;
        assert_eq!(on_cycle_start(&cx, &mut cycle, false).await.unwrap(), CycleOutcome::Continue);
        remote::set_locked_target(f.source, f.victim, false);
        let before = remote::condition(&world, system, f.victim).await.now[1];
        assert!(matches!(on_cycle_end(&cx, &mut cycle).await.unwrap(), CycleOutcome::Stop(_) | CycleOutcome::Ended { .. }));
        assert_eq!(remote::condition(&world, system, f.victim).await.now[1], before);
        assert!(cycle.inputs.members[0].spool_applied.is_none(), "refusal never advances");
        world.with(system, move |s| end::cycle_stop(s, cycle)).await.unwrap();
        // Exercise RPC payment, safety and heat as well as the end consumer.
        client.login.role = 0;
        remote::set_locked_target(f.source, f.victim, true);
        let name = fixture::effect_name(&sde, EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER);
        let args = [Value::Int(f.module), Value::str(name), Value::Int(f.victim), Value::Int(1)];
        world.remove_ball(system, f.victim).await;
        let mut distant = remote::ball(f.victim, hull, f.target);
        distant.pos = [1e9, 0.0, 0.0];
        distant.old_pos = distant.pos;
        fixture::admit(&db, &world, system, distant).await;
        remote::set_locked_target(f.source, f.victim, true);
        let before_range = remote::condition(&world, system, f.victim).await.now[1];
        assert!(fixture::dogma_call(&mut client, "Activate", &args).await.is_err(), "out of repair range");
        assert_eq!(remote::condition(&world, system, f.victim).await.now[1], before_range);
        world.remove_ball(system, f.victim).await;
        fixture::admit(&db, &world, system, remote::ball(f.victim, hull, f.target)).await;
        remote::install_half(&world, system, f.victim,
            Fit::load_in_space(&db, &world, system, f.target, f.victim).await.unwrap()).await;
        remote::set_locked_target(f.source, f.victim, true);
        let (scene_tx, mut scene_rx) = tokio::sync::mpsc::unbounded_channel();
        world.observe(system, f.source, f.ship, scene_tx).await.unwrap();
        let before = remote::condition(&world, system, f.victim).await.now[1];
        crate::services::crimewatch::control::set_timer(&db, &world, f.target,
            crate::services::crimewatch::control::TimerChange {
                kind: crate::services::crimewatch::control::TimerKind::Criminal, duration_ms: 60_000,
            }).await.unwrap();
        assert!(fixture::dogma_call(&mut client, "Activate", &args).await.is_err(), "full safety refuses criminal assistance");
        assert_eq!(remote::condition(&world, system, f.victim).await.now[1], before);
        crate::services::crimewatch::control::clear(&db, &world, f.target).await.unwrap();
        fixture::gm_value(&mut client, f.module, infinity_core::consts::dogma::ATTR_CAPACITOR_NEED, 1e30).await;
        client.login.role = 0;
        assert!(fixture::dogma_call(&mut client, "Activate", &args).await.is_ok(), "RPC admits the cycle before its capacitor payment");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let (event, values) = notices.recv().await.expect("cycle notification");
                if event == "OnEffectMessage" && values.first() == Some(&Value::str("NotEnoughCharge")) { break; }
            }
        }).await.expect("insufficient capacitor refuses the scheduled cycle");
        assert!(world.after(system, 0).await);
        assert!(!state().active.contains_key(&f.module), "unpaid cycle retires");
        assert_eq!(remote::condition(&world, system, f.victim).await.now[1], before);
        fixture::gm_value(&mut client, f.module, infinity_core::consts::dogma::ATTR_CAPACITOR_NEED, 1.0).await;
        let duration = sde.dogma.effect(EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER).unwrap().duration_attribute_id.unwrap();
        fixture::gm_value(&mut client, f.module, duration, 1_500.0).await;
        // Client/SDE Thermodynamics prerequisite for overload.
        const THERMODYNAMICS: i32 = 28164;
        crate::services::skills::gm::apply(&mut client, f.source,
            infinity_social::skills::gm::Change::Set(vec![(THERMODYNAMICS, 5)])).await.unwrap();
        let overload = sde.types.effects(module_type).iter().find(|row|
            sde.dogma.effect(row.effect_id).is_some_and(|effect| effect.effect_category == Some(5))).unwrap().effect_id;
        let overload_args = [Value::Int(f.module), Value::Int(i64::from(overload))];
        assert!(fixture::dogma_call(&mut client, "Overload", &overload_args).await.is_ok());
        assert!(crate::services::effects::heat::overloaded_modules().contains(&f.module));
        client.login.role = 0;
        assert!(fixture::dogma_call(&mut client, "Activate", &args).await.is_ok());
        assert!(world.after(system, 500).await);
        let heated = crate::services::effects::heat::ship_state(&world, system, f.ship).await.unwrap();
        assert!(heated.iter().any(|rack| rack.heat > 0.0 && rack.incoming > 0.0), "active repair cycle generates heat");
        assert!(world.after(system, 3_000).await);
        assert!(remote::condition(&world, system, f.victim).await.now[1] > before);
        assert!(!state().active.contains_key(&f.module), "one-shot activation retires");
        let mut beam_start = false;
        while let Ok(delivery) = scene_rx.try_recv() {
            let crate::space::SceneDelivery::Destiny(events) = delivery else { continue };
            for event in events.events() {
                let Value::Tuple(parts) = event else { continue };
                let Some(Value::Tuple(call)) = parts.get(1) else { continue };
                if call.first() != Some(&Value::str("OnSpecialFX")) { continue; }
                let Some(Value::Tuple(values)) = call.get(1) else { continue };
                if values.get(1) == Some(&Value::Int(f.module)) && values.get(7) == Some(&Value::Int(1)) {
                    assert_eq!(values.get(13), Some(&crate::services::effects::spool::graphic_info(
                        crate::services::effects::spool::SpoolParameters { step: 0.3, maximum: 0.15 })));
                    beam_start = true;
                }
            }
        }
        assert!(beam_start, "repair beam has its required client graphicInfo");
        let stopped = crate::services::effects::heat::ship_state(&world, system, f.ship).await.unwrap();
        assert!(stopped.iter().all(|rack| rack.incoming == 0.0), "stopped cycle has no heat source");
        assert!(fixture::dogma_call(&mut client, "StopOverload", &overload_args).await.is_ok());
        assert!(!crate::services::effects::heat::overloaded_modules().contains(&f.module));
        let old_heat = heated.iter().map(|rack| rack.heat).sum::<f64>();
        assert!(world.after(system, 1_000).await);
        let cooled = crate::services::effects::heat::ship_state(&world, system, f.ship).await.unwrap();
        assert!(cooled.iter().map(|rack| rack.heat).sum::<f64>() < old_heat);
    }).await;
    remote::set_locked_target(f.source, f.victim, false);
    remote::set_locked_target(f.source, other.ship, false);
    if let Some(active) = state().active.remove(&f.module) { active.stop.store(true, Ordering::Relaxed); }
    state().activation_generation.remove(&f.module);
    crate::services::effects::heat::clear_character(f.source);
    world.unobserve(f.source);
    for (ship, pilot) in [(f.ship, f.source), (f.victim, f.target)] {
        world.remove_ball(system, ship).await;
        world.unregister_pilot_generation(pilot, None);
        crate::services::combat::forget_ship(ship);
    }
    world.flush_positions().await.unwrap();
    cleanup_ship(&db, Some(&*world), other).await.unwrap();
    fixture::cleanup_business_rows(&db, f).await;
    let rows = crate::services::tests::fixture::capture_fixture_rows(&db, &[
        crate::services::tests::fixture::Fixture { account: f.account, character: f.source },
        crate::services::tests::fixture::Fixture { account: f.account, character: f.target },
    ], &[f.ship, f.victim, f.module]).await.unwrap();
    remote::cleanup(&db, f).await.unwrap();
    crate::services::tests::fixture::assert_fixture_removed(&db, &rows).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
