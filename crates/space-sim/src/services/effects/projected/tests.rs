use crate::services::fit::Fit;
use super::*;



#[test]
fn same_id_resonance_operand_stays_raw_while_receiver_value_clamps() {
    use infinity_core::consts::dogma::ATTR_ARMOR_EM_DAMAGE_RESONANCE as RESONANCE;
    use crate::services::effects::EffectKind;
    crate::tests::init_config();
    let floor = infinity_config::game().combat.resonance_floor;
    assert_eq!(floor, 0.05);
    // A same-ID projected operand (modifying == modified) stored below the
    // floor: the snapshot must keep the raw source value while the public
    // boundary value() reports the floored effective value.
    let sde = infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT));
    let source_module = -7;
    let projection = Projection { source_ship: -1, kind: EffectKind::Modifiers, until_ms: i64::MAX,
        source: crate::services::effects::projection::ProjectionSource::Module(source_module), source_type: 1, effect_id: 1, values: vec![(RESONANCE, 0.01)],
        charge_values: vec![], charge_type: None, resistance_attribute: None, scramble: None };
    let fit = Fit::for_space_type(sde, 1, vec![projection]);
    let key = Key::Projected(source_module);
    assert_eq!(fit.dogma.value(key, RESONANCE), floor);
    let rows = [Modifier { func: "ItemModifier".into(), domain: "targetID".into(),
        op: infinity_core::consts::dogma::operations::OP_POST_MUL, modified: RESONANCE, modifying: RESONANCE,
        group: None, skill: None, target_category: None }];
    let mut values = Vec::new();
    snapshot_rows(&fit.dogma, key, &rows, &mut values);
    assert_eq!(values, [(RESONANCE, 0.01, infinity_core::consts::dogma::operations::OP_POST_MUL)]);
}


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn player_scrambler_lands_on_aligning_ship_before_warp_activation() {
    use infinity_core::consts::{CATEGORY_MODULE, CATEGORY_SHIP, FLAG_FITTING_FIRST,
        dogma::{ATTR_MASS, ATTR_MAX_VELOCITY, ATTR_SPEED_FACTOR, ATTR_WARP_SCRAMBLE_STATUS, EFFECT_MICROWARPDRIVE, EFFECT_WARP_SCRAMBLE}};
    use crate::services::combat::{self, ActiveModule, Ctx};
    use crate::services::combat::tests::remote_repair_db as fixture;
    use crate::services::effects::{behaviors::{on_activate, Activation}, lifecycle::{ActivationOwner, Cycle, Module, NativeCombatGeneration}, registry};
    use marshal::Value;
    use std::sync::atomic::{AtomicBool, Ordering};

    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let db = crate::services::effects::tests::fixture::cycle_observer(db);
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let effect = registry::resolve(&sde, EFFECT_WARP_SCRAMBLE).unwrap();
    let module_type = sde.types.iter().find(|t| t.published == Some(true)
        && t.category_id == Some(CATEGORY_MODULE)
        && t.effects().iter().any(|e| e.effect_id == EFFECT_WARP_SCRAMBLE))
        .expect("published scrambler").type_id;
    let source_fit = Fit::for_space_type(sde.clone(), module_type, vec![]);
    let (mut module_values, mut charge_values) = (Vec::new(), Vec::new());
    snapshot(&source_fit.dogma, Key::Ship, &effect, None, &mut module_values, &mut charge_values);
    let projection = Projection { source_ship: -1, source: crate::services::effects::projection::ProjectionSource::Module(-2), source_type: module_type,
        effect_id: EFFECT_WARP_SCRAMBLE, kind: effect.kind, until_ms: i64::MAX,
        values: module_values.into_iter().map(|(id, value, _)| (id, value)).collect(),
        charge_values: charge_values.into_iter().map(|(id, value, _)| (id, value)).collect(), charge_type: None, resistance_attribute: None, scramble: None };
    let boost_attr = sde.dogma.attributes_by_name("speedBoostFactor").next().unwrap().attribute_id;
    let mwd_effect = registry::resolve(&sde, EFFECT_MICROWARPDRIVE).unwrap();
    let duration_attr = mwd_effect.attribute(registry::EffectAttribute::Duration).unwrap();
    let mwd_type = sde.types.iter().find(|t| t.published == Some(true)
        && t.category_id == Some(CATEGORY_MODULE)
        && t.effects().iter().any(|e| e.effect_id == EFFECT_MICROWARPDRIVE)
        && t.fit_attribute(ATTR_SPEED_FACTOR).is_some_and(|v| v > 0.0)
        && t.fit_attribute(boost_attr).is_some_and(|v| v > 0.0)
        && t.fit_attribute(duration_attr).is_some_and(|v| (10_000.0..=30_000.0).contains(&v)))
        .expect("published microwarpdrive with thrust").type_id;
    let mwd_name = sde.dogma.effect(EFFECT_MICROWARPDRIVE).unwrap().name.clone().unwrap();
    let ship_type = sde.types.iter().filter(|t| t.published == Some(true)
        && t.category_id == Some(CATEGORY_SHIP)
        && [infinity_core::consts::dogma::ATTR_SHIELD_CAPACITY, infinity_core::consts::dogma::ATTR_ARMOR_HP,
            infinity_core::consts::dogma::ATTR_STRUCTURE_HP, infinity_core::consts::dogma::ATTR_SHIELD_RECHARGE_RATE,
            infinity_core::consts::dogma::ATTR_CAPACITOR_CAPACITY, infinity_core::consts::dogma::ATTR_RECHARGE_RATE]
            .iter().all(|&a| t.attribute(a).is_some_and(|v| v > 10.0))
        && t.fit_attribute(ATTR_MASS).is_some_and(|v| v > 0.0)
        && t.fit_attribute(ATTR_MAX_VELOCITY).is_some_and(|v| v > 0.0)
        && Fit::for_space_type(sde.clone(), t.type_id, vec![]).dogma.value(Key::Ship, ATTR_WARP_SCRAMBLE_STATUS) == 0.0
        && Fit::for_space_type(sde.clone(), t.type_id, vec![projection.clone()]).dogma.value(Key::Ship, ATTR_WARP_SCRAMBLE_STATUS) > 0.0)
        .max_by(|a, b| a.attribute(infinity_core::consts::dogma::ATTR_CAPACITOR_CAPACITY).unwrap()
            .total_cmp(&b.attribute(infinity_core::consts::dogma::ATTR_CAPACITOR_CAPACITY).unwrap()))
        .expect("ship with health and capacitor").type_id;
    let f = fixture::create(&db, ship_type, module_type, 1).await.unwrap();
    let mwd = infinity_storage::dao::items::creation::rookie_ship(&db, mwd_type, f.target, f.victim, infinity_core::consts::FLAG_MED_SLOT_FIRST).await.unwrap();
    db.execute("UPDATE game.items SET online = true WHERE item_id = $1", &[&mwd]).await.unwrap();
    let world = World::new(db.clone(), sde.clone(), 1);
    let w = world.clone();
    let d = db.clone();
    let result = tokio::spawn(async move {
        let (notify, _rx) = tokio::sync::mpsc::unbounded_channel();
        w.register_pilot(f.source, notify.clone());
        let (target_notify, _target_rx) = tokio::sync::mpsc::unbounded_channel();
        w.register_pilot(f.target, target_notify.clone());
        w.add_ship(1, fixture::ball(f.ship, ship_type, f.source)).await.unwrap();
        let mut target = fixture::ball(f.victim, ship_type, f.target);
        target.free = true;
        w.add_ship(1, target).await.unwrap();
        let fit = Fit::load_in_space(&d, &w, 1, f.source, f.ship).await.unwrap();
        fixture::install_half(&w, 1, f.ship, Fit::load_in_space(&d, &w, 1, f.source, f.ship).await.unwrap()).await;
        fixture::install_half(&w, 1, f.victim, Fit::load_in_space(&d, &w, 1, f.target, f.victim).await.unwrap()).await;
        crate::services::tests::fixture::bind_cold(&w, 1, ship_type, &[(f.source, f.ship), (f.target, f.victim)]).await;
        let baseline = Fit::load_in_space(&d, &w, 1, f.target, f.victim).await.unwrap().dogma.value(Key::Ship, ATTR_MAX_VELOCITY);
        let identity = infinity_service::identity::Identity { char_id: f.target, corp_id: 1, ship_id: Some(f.victim), station_id: None, system_id: Some(1) };
        crate::services::effects::lifecycle::activate(&identity, &d, &w, w.sde(), Some(1),
            target_notify, f.account, mwd, &mwd_name, None, 100, |_| Ok(())).await.unwrap();
        for _ in 0..100 {
            let boosted = Fit::load_in_space(&d, &w, 1, f.target, f.victim).await.unwrap().dogma.value(Key::Ship, ATTR_MAX_VELOCITY);
            if combat::active_modules().contains(&mwd) && boosted > baseline
                && w.ball(1, f.victim).await.is_some_and(|b| f64::from(b.max_vel) > baseline) { break; }
            assert!(w.after(1, 100).await);
        }
        assert!(combat::active_modules().contains(&mwd), "real MWD activation did not remain active");
        let boosted = Fit::load_in_space(&d, &w, 1, f.target, f.victim).await.unwrap().dogma.value(Key::Ship, ATTR_MAX_VELOCITY);
        assert!(boosted > baseline, "MWD did not boost fitted speed");
        assert!(f64::from(w.ball(1, f.victim).await.unwrap().max_vel) > baseline, "actor did not apply MWD speed");
        let (destiny_tx, mut destiny_rx) = tokio::sync::mpsc::unbounded_channel();
        w.observe(1, f.target, f.victim, destiny_tx).await.unwrap();
        // Controlled kinematics keep alignment pending after proving the real MWD boost.
        w.with(1, move |s| s.command(f.victim, |b, _, _| {
            b.max_vel = 0.0;
            b.vel = [0.0; 3];
            Vec::new()
        })).await.unwrap();
        assert!(w.after(1, 1500).await);
        while let Ok(delivery) = destiny_rx.try_recv() {
            match delivery {
                crate::space::SceneDelivery::Destiny(_) => {}
                crate::space::SceneDelivery::Notify { event, .. } => assert_eq!(event, "OnFleetStateChange"),
            }
        }
        let called = Arc::new(AtomicBool::new(false));
        let exit = called.clone();
        let guard = w.begin_warp_arrival(1, Box::new(move |_| { exit.store(true, Ordering::SeqCst); })).await.unwrap();
        let accepted = crate::services::ship::warp_pilot(&d, &w, 1, f.target, f.victim,
            crate::space::system::warp::WarpDestination::Exact([1_000_000.0, 0.0, 0.0]), Some(guard.id()), None).await.unwrap();
        assert!(accepted);
        drop(guard);
        assert!(w.after(1, 1500).await);
        assert!(w.ball(1, f.victim).await.is_some_and(|b| b.mode == crate::space::MODE_WARP && !b.is_warping()));
        assert!(combat::active_modules().contains(&mwd), "MWD stopped before scramble application");
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut state = combat::state();
            state.active.insert(f.module, ActiveModule { char_id: f.source, stop: stop.clone(), forced_inactive: false });
            state.activation_generation.insert(f.module, stop.clone());
        }
        fixture::set_locked_target(f.source, f.victim, true);
        crate::services::crimewatch::control::set_safety(&d, &w, f.source, crate::services::crimewatch::control::SafetyLevel::None).await.unwrap();
        let cx = Ctx { db: d.clone(), world: w.clone(), notify, char_id: f.source, ship_id: f.ship, system_id: 1 };
        on_activate(&cx, &fit, &Activation { effect: effect.clone(),
            module: Module { id: f.module, type_id: module_type, flag: FLAG_FITTING_FIRST },
            target: Some(f.victim), aim: None }).await.unwrap();
        let generation = crate::space::targeting::next_generation();
        let mut cycle = Cycle { cx: cx.clone(), modules: vec![Module { id: f.module, type_id: module_type, flag: FLAG_FITTING_FIRST }],
            presented_effect: effect.id, effect, target: Some(f.victim), repeat: 2, stop: stop.clone(),
            owner: ActivationOwner { master: f.module, generation: stop, armed: true,
                combat_generations: vec![NativeCombatGeneration { module_id: f.module, generation, sequence: 0 }],
                pending_combat: None, world: Arc::downgrade(&w), system: 1 },
            started: 0, charge_type: None, cycles: 0, duration_ms: 60_000.0, nominal_start: 0,
            other: None, repair_amount: 0.0, illegal: false,
            source_membership: None, target_type: None, inputs: crate::services::effects::parameters::CycleInputs::default() };
        cycle = crate::services::effects::tests::fixture::capture_cycle(cycle).await;
        crate::services::effects::tests::fixture::clear_cycles(f.module);
        let (module, victim) = (f.module, f.victim);
        w.with(1, move |s| { let now = s.now_ms(); crate::services::effects::lifecycle::cycle_start(s, cycle, now); }).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let landed = w.with(1, move |s| s.projections_on(victim).iter().any(|projection| projection.source.item_id() == module)).await.unwrap();
                if landed { break; }
                assert!(w.after(1, 100).await);
            }
        }).await.expect("the first scheduled scramble upserted");
        let status = Fit::load_in_space(&d, &w, 1, f.target, f.victim).await.unwrap().dogma.value(Key::Ship, ATTR_WARP_SCRAMBLE_STATUS);
        assert!(status > 0.0, "scrambler did not overcome target resistance: {status}");
        assert!(!combat::active_modules().contains(&mwd), "scramble did not remove MWD from active Fit input");
        assert!(combat::state().active.get(&mwd).is_none_or(|active| active.forced_inactive),
            "running MWD was not forced inactive");
        let blocked_speed = Fit::load_in_space(&d, &w, 1, f.target, f.victim).await.unwrap().dogma.value(Key::Ship, ATTR_MAX_VELOCITY);
        assert!((blocked_speed - baseline).abs() <= baseline.abs().max(1.0) * 1e-10,
            "forced-inactive MWD still changes fitted speed");
        w.with(1, move |s| s.command(f.victim, |b, _, _| {
            b.max_vel = 100.0;
            b.vel = [100.0, 0.0, 0.0];
            Vec::new()
        })).await.unwrap();
        assert!(w.after(1, 1500).await);
        assert_eq!(w.ball(1, f.victim).await.unwrap().mode, crate::space::MODE_STOP, "scrambled aligning ship did not stop");
        let mut saw_stop = false;
        while let Ok(delivery) = destiny_rx.try_recv() {
            let batch = match delivery {
                crate::space::SceneDelivery::Destiny(batch) => batch,
                crate::space::SceneDelivery::Notify { event, .. } => { assert_eq!(event, "OnFleetStateChange"); continue; }
            };
            saw_stop |= batch.events().iter().any(|v| {
                let Value::Tuple(parts) = v else { return false };
                let Value::Tuple(call) = &parts[1] else { return false };
                call[0].as_bytes() == Some(b"Stop") && call[1] == Value::Tuple(vec![Value::Int(f.victim)])
            });
        }
        assert!(saw_stop, "scramble cancellation did not publish Stop");
        assert!(!called.load(Ordering::SeqCst));
        tokio::time::timeout(std::time::Duration::from_secs(180), async {
            while crate::services::effects::tests::fixture::completed_cycles(f.module) < 2 {
                assert!(w.after(1, 100).await);
            }
        }).await.expect("two scheduled projection cycles");
        assert_eq!(crate::services::effects::tests::fixture::completed_cycles(f.module), 2);
        crate::services::effects::tests::fixture::clear_cycles(f.module);
        fixture::set_locked_target(f.source, f.victim, false);
    }).await;
    if let Some(active) = combat::state().active.get(&mwd) {
        active.stop.store(true, Ordering::Relaxed);
    }
    for _ in 0..350 {
        let retired = { let state = combat::state(); !state.active.contains_key(&mwd) && !state.activation_generation.contains_key(&mwd) };
        if retired { break; }
        assert!(world.after(1, 100).await);
    }
    let mwd_retired = { let state = combat::state(); !state.active.contains_key(&mwd) && !state.activation_generation.contains_key(&mwd) };
    fixture::set_locked_target(f.source, f.victim, false);
    world.remove_ball(1, f.ship).await;
    world.remove_ball(1, f.victim).await;
    world.unregister_pilot_generation(f.source, None);
    world.unregister_pilot_generation(f.target, None);
    world.flush_positions().await.unwrap();
    combat::forget_ship(f.ship);
    combat::forget_ship(f.victim);
    drop(world);
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        crate::services::tests::fixture::cleanup_progress(tx, &[f.account, f.source, f.target], &[f.source, f.target]).await
    }), |(), ()| async { Ok(()) }).await.unwrap();
    db.execute("DELETE FROM game.item_attributes WHERE item_id = $1", &[&mwd]).await.unwrap();
    db.execute("DELETE FROM game.items WHERE item_id = $1 AND owner_id = $2 AND location_id = $3", &[&mwd, &f.target, &f.victim]).await.unwrap();
    fixture::cleanup(&db, f).await.unwrap();
    assert!(mwd_retired, "MWD lifecycle did not retire during fixture cleanup");
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn support_projection_checks_safety_before_insertion() {
    use crate::services::combat::{self, ActiveModule, tests::remote_repair_db as fixture};
    use crate::services::crimewatch::control::{self, SafetyLevel, TimerChange, TimerKind};
    use crate::services::effects::{parameters::{ProjectionInputs, Ranges}, registry};
    use infinity_core::consts::{CATEGORY_MODULE, CATEGORY_SHIP};
    use std::sync::atomic::AtomicBool;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let (module_type, effect) = sde.types.iter().filter(|t| t.category_id == Some(CATEGORY_MODULE))
        .find_map(|t| t.effects().iter().find_map(|e| {
            let effect = registry::resolve(&sde, e.effect_id)?;
            let row = sde.dogma.effect(e.effect_id)?;
            (matches!(effect.kind, super::super::EffectKind::Projected { .. }) && row.is_assistance && !row.is_offensive)
                .then_some((t.type_id, effect))
        })).expect("projected assistance effect");
    let ship_type = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SHIP)
        && [infinity_core::consts::dogma::ATTR_CAPACITOR_CAPACITY, infinity_core::consts::dogma::ATTR_RECHARGE_RATE]
            .iter().all(|&attr| t.attribute(attr).is_some_and(|v| v > 100.0))).unwrap().type_id;
    let system = sde.map.systems().find(|s| s.security.is_some_and(|v| v > 0.0 && v < infinity_config::game().crimewatch.highsec_threshold)).unwrap().solar_system_id;
    let f = fixture::create(&db, ship_type, module_type, system).await.unwrap();
    let scramble_effect = registry::resolve(&sde, infinity_core::consts::dogma::EFFECT_WARP_SCRAMBLE).unwrap();
    let scramble_type = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_MODULE)
        && t.effects().iter().any(|e| i64::from(e.effect_id) == scramble_effect.id)).unwrap().type_id;
    let scramble = infinity_storage::dao::items::creation::rookie_ship(&db, scramble_type, f.source, f.ship, infinity_core::consts::FLAG_MED_SLOT_FIRST).await.unwrap();
    db.execute("UPDATE game.items SET online=true WHERE item_id=$1", &[&scramble]).await.unwrap();
    let discharge = scramble_effect.attribute(registry::EffectAttribute::Discharge).unwrap();
    infinity_storage::dao::items::dogma::set_override(&db, scramble, discharge, 10.0).await.unwrap();
    let world = World::new(db.clone(), sde, 1);
    let w = world.clone();
    let d = db.clone();
    let result = tokio::spawn(async move {
        let [_source_rx, _target_rx] = fixture::install_pair(&d, &w, system, f, ship_type).await;
        crate::services::tests::fixture::bind_cold(&w, system, ship_type, &[(f.source, f.ship), (f.target, f.victim)]).await;
        let fit = Fit::load_in_space(&d, &w, system, f.source, f.ship).await.unwrap();
        let (mut module_values, mut charge_values) = (Vec::new(), Vec::new());
        snapshot(&fit.dogma, Key::Module(f.module), &effect, None, &mut module_values, &mut charge_values);
        let inputs = Arc::new(ProjectionInputs { ranges: Ranges { optimal: 1000.0, falloff: 0.0 },
            charge_type: None, module_values, charge_values, resistance_attribute: None });
        fixture::set_locked_target(f.source, f.victim, true);
        let generation = Arc::new(AtomicBool::new(false));
        combat::state().active.insert(f.module, ActiveModule { char_id: f.source, stop: generation.clone(), forced_inactive: false });
        control::set_safety(&d, &w, f.source, SafetyLevel::Full).await.unwrap();
        let deadline = control::set_timer(&d, &w, f.target, TimerChange { kind: TimerKind::Weapons, duration_ms: 60_000 }).await.unwrap().weapons;
        control::set_timer(&d, &w, f.target, TimerChange { kind: TimerKind::Suspect, duration_ms: 60_000 }).await.unwrap();
        let player = Some((f.source, generation));
        assert!(insert(&w, system, f.ship, f.victim, f.module, module_type, &effect, 60_000.0, inputs.clone(), None, player.clone(), false, None).await.is_err());
        assert!(w.with(system, move |s| s.projections_on(f.victim).is_empty()).await.unwrap());
        assert_eq!(control::snapshot(&d, f.source).await.unwrap().weapons, None);
        control::set_safety(&d, &w, f.source, SafetyLevel::None).await.unwrap();
        insert(&w, system, f.ship, f.victim, f.module, module_type, &effect, 60_000.0, inputs.clone(), None, player.clone(), false, None).await.unwrap();
        assert_eq!(w.with(system, move |s| s.projections_on(f.victim).len()).await.unwrap(), 1);
        assert_eq!(control::snapshot(&d, f.source).await.unwrap().weapons, deadline);
        control::set_safety(&d, &w, f.source, SafetyLevel::Full).await.unwrap();
        assert!(insert(&w, system, f.ship, f.victim, f.module, module_type, &effect, 60_000.0, inputs, None, player, false, None).await.is_err());
        assert_eq!(w.with(system, move |s| s.projections_on(f.victim).len()).await.unwrap(), 1);
        w.with(system, move |s| s.remove_projection(crate::services::effects::projection::ProjectionSource::Module(f.module))).await.unwrap();
        control::clear(&d, &w, f.target).await.unwrap();
        let illegal = crate::services::crimewatch::classify(&d, &w, system, f.source, f.target).await.unwrap();
        assert!(illegal, "clean target must be unsafe in empire space");
        control::set_safety(&d, &w, f.source, SafetyLevel::None).await.unwrap();
        let fit = Fit::load_in_space(&d, &w, system, f.source, f.ship).await.unwrap();
        let (mut values, mut charges) = (Vec::new(), Vec::new());
        snapshot(&fit.dogma, Key::Module(scramble), &scramble_effect, None, &mut values, &mut charges);
        let optimal = fit.dogma.value(Key::Module(scramble), scramble_effect.attribute(registry::EffectAttribute::Range).unwrap());
        assert!(optimal > 0.0);
        let inputs = Arc::new(ProjectionInputs { ranges: Ranges { optimal, falloff: 0.0 },
            charge_type: None, module_values: values, charge_values: charges, resistance_attribute: None });
        let identity = infinity_service::identity::Identity { char_id: f.source, corp_id: 1, ship_id: Some(f.ship), station_id: None, system_id: Some(system) };
        let effect_name = w.sde().dogma.effect(infinity_core::consts::dogma::EFFECT_WARP_SCRAMBLE).unwrap().name.clone().unwrap();
        let (notify, mut module_rx) = tokio::sync::mpsc::unbounded_channel();
        let (destiny, mut scene_rx) = tokio::sync::mpsc::unbounded_channel();
        w.observe(system, f.source, f.ship, destiny).await.unwrap();
        while scene_rx.try_recv().is_ok() {}
        let cap = crate::services::combat::groups_health::capacitor_snapshot(&d, &w, system, f.ship).await.unwrap().unwrap().level;
        control::set_safety(&d, &w, f.source, SafetyLevel::Full).await.unwrap();
        let refused = crate::services::effects::lifecycle::activate(&identity, &d, &w, w.sde(), Some(system),
            notify.clone(), f.account, scramble, &effect_name, Some(f.victim), 2, |_| Ok(())).await;
        assert!(matches!(refused, Err(infinity_service::call::CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY));
        assert_eq!(crate::services::combat::groups_health::capacitor_snapshot(&d, &w, system, f.ship).await.unwrap().unwrap().level, cap);
        while let Ok((event, args)) = module_rx.try_recv() { assert!(event != "OnGodmaShipEffect" || args.first() != Some(&marshal::Value::Int(scramble))); }
        w.with(system, |_| ()).await.unwrap();
        while let Ok(delivery) = scene_rx.try_recv() {
            if let crate::space::SceneDelivery::Destiny(events) = delivery {
                for event in &events.events() {
                    let marshal::Value::Tuple(parts) = event else { continue };
                    let Some(marshal::Value::Tuple(call)) = parts.get(1) else { continue };
                    assert!(!matches!((call.first(), call.get(1)), (Some(name), Some(marshal::Value::Tuple(args))) if *name == marshal::Value::str("OnSpecialFX") && args.get(1) == Some(&marshal::Value::Int(scramble))));
                }
            }
        }
        control::set_safety(&d, &w, f.source, SafetyLevel::None).await.unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        combat::state().active.insert(scramble, ActiveModule { char_id: f.source, stop: stop.clone(), forced_inactive: false });
        let make_attempt = || {
            let w = w.clone();
            async move {
                let generation = crate::space::targeting::next_generation();
                let facts = w.with(system, move |s| s.prepare_combat_source(f.ship, Some(scramble), Some(i64::from(infinity_core::consts::dogma::EFFECT_WARP_SCRAMBLE)), Some(scramble_type),
                    infinity_service::facts::FactOrigin::Natural, generation, 1, 1, |_| true)).await.unwrap().unwrap();
                crate::services::effects::space_source::PreparedCombatAttempt::new(facts, Arc::downgrade(&w), system).enqueue_canonical(&w).await.unwrap()
            }
        };
        let (receipt, handle) = super::super::tests::fixture::fenced(f.source, async {
            insert(&w, system, f.ship, f.victim, scramble, scramble_type, &scramble_effect, 60_000.0,
                inputs.clone(), None, Some((f.source, stop.clone())), illegal, Some(make_attempt().await)).await.unwrap();
            let owner = f.source;
            let found = w.with(system, move |s| {
                let retained = s.retained_crimes_for_owner(owner);
                let handle = s.projections_on(f.victim).iter().find(|projection| projection.source.item_id() == scramble).and_then(|projection| projection.scramble);
                (retained, handle)
            }).await.unwrap();
            assert_eq!(found.0.len(), 1, "one receipt while the character row is held");
            let receipt = found.0.into_iter().next().unwrap();
            let key = receipt.key().to_owned();
            assert!(crate::dao::progress::source(&d, "business", &key).await.unwrap().is_none(), "canonical row is absent while fenced");
            (receipt, found.1.expect("accepted scramble"))
        }).await;
        let stored = super::super::tests::fixture::committed_row(&d, receipt).await;
        let crate::lua::events::GameEvent::CrimeAccepted { aggressor, target_owner, .. } = &stored.event else { panic!("stored offense is not the accepted crime") };
        assert_eq!(*aggressor, f.source);
        assert!(matches!(target_owner, crate::lua::events::combat::AcceptedOwner::Character { character, .. } if *character == f.target));
        control::set_safety(&d, &w, f.source, SafetyLevel::Full).await.unwrap();
        assert!(insert(&w, system, f.ship, f.victim, scramble, scramble_type, &scramble_effect, 60_000.0,
            inputs, None, Some((f.source, stop)), illegal, Some(make_attempt().await)).await.is_err());
        let retained = w.with(system, move |s| s.projections_on(f.victim).iter()
            .find(|p| p.source.item_id() == scramble).and_then(|p| p.scramble)).await.unwrap();
        assert_eq!(retained, Some(handle), "refusal must preserve the accepted projection");
        let count = w.with(system, move |s| {
            s.remove_projection(crate::services::effects::projection::ProjectionSource::Module(scramble));
            let frame = crate::space::snapshot::capture_fact_checkpoint(s).unwrap().unwrap();
            frame.events().filter_map(|event| match event.event {
                crate::lua::events::GameEvent::WarpScrambleApplied { slices, .. } =>
                    Some(slices.iter().map(|slice| slice.successful_count).sum::<u64>()),
                _ => None,
            }).sum::<u64>()
        }).await.unwrap();
        assert_eq!(count, 1, "refusal must not admit a second scramble fact");
        combat::state().active.remove(&scramble);
        while module_rx.try_recv().is_ok() {}
        while scene_rx.try_recv().is_ok() {}
        control::set_safety(&d, &w, f.source, SafetyLevel::None).await.unwrap();
        crate::services::effects::lifecycle::activate(&identity, &d, &w, w.sde(), Some(system),
            notify, f.account, scramble, &effect_name, Some(f.victim), 2, |_| Ok(())).await.unwrap();
        let (event, args) = module_rx.recv().await.expect("accepted module notification");
        assert_eq!(event, "OnGodmaShipEffect");
        assert_eq!(args.first(), Some(&marshal::Value::Int(scramble)));
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                if let crate::space::SceneDelivery::Destiny(events) = scene_rx.recv().await.unwrap() {
                    if events.events().iter().any(|event| matches!(event, marshal::Value::Tuple(parts)
                        if matches!(parts.get(1), Some(marshal::Value::Tuple(call)) if call.first() == Some(&marshal::Value::str("OnSpecialFX")) && matches!(call.get(1), Some(marshal::Value::Tuple(args)) if args.get(1) == Some(&marshal::Value::Int(scramble)))))) { break; }
                }
            }
        }).await.expect("accepted scramble FX");
        let first = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let level = crate::services::combat::groups_health::capacitor_snapshot(&d, &w, system, f.ship).await.unwrap().unwrap().level;
                if level < cap { break level; }
                assert!(w.after(system, 100).await);
            }
        }).await.expect("first accepted scramble cycle");
        assert!(crate::services::crimewatch::retaliation_allowed(f.source, f.target, infinity_core::time::filetime_now()));
        control::set_safety(&d, &w, f.source, SafetyLevel::Full).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let level = crate::services::combat::groups_health::capacitor_snapshot(&d, &w, system, f.ship).await.unwrap().unwrap().level;
                if level < first { break; }
                assert!(w.after(system, 100).await);
            }
        }).await.expect("live engagement allows the next Full cycle");
        w.unobserve(f.source);
    }).await;
    fixture::set_locked_target(f.source, f.victim, false);
    combat::state().active.remove(&f.module);
    combat::state().active.remove(&scramble);
    control::clear(&db, &world, f.source).await.unwrap();
    control::clear(&db, &world, f.target).await.unwrap();
    fixture::remove_pair(&world, system, f).await;
    world.flush_positions().await.unwrap();
    db.execute("DELETE FROM game.items WHERE item_id=$1 AND owner_id=$2 AND location_id=$3", &[&scramble, &f.source, &f.ship]).await.unwrap();
    drop(world);
    super::super::tests::fixture::cleanup_business_rows(&db, f).await;
    fixture::cleanup(&db, f).await.unwrap();
    result.unwrap();
}

struct ScrambleScene {
    db: crate::db::Db,
    world: Arc<World>,
    system: i64,
    f: crate::services::combat::tests::remote_repair_db::Fixture,
    module_type: i32,
    effect: crate::services::effects::registry::Effect,
    security_before: f64,
    rights_before: i64,
}


async fn scramble_scene() -> ScrambleScene {
    use crate::services::combat::tests::remote_repair_db as fixture;
    use crate::services::effects::registry;
    use infinity_core::consts::{CATEGORY_MODULE, CATEGORY_SHIP, dogma::EFFECT_WARP_SCRAMBLE};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let effect = registry::resolve(&sde, EFFECT_WARP_SCRAMBLE).unwrap();
    let module_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE)
        && t.effects().iter().any(|e| e.effect_id == EFFECT_WARP_SCRAMBLE)).expect("published scrambler").type_id;
    let ship_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && [infinity_core::consts::dogma::ATTR_CAPACITOR_CAPACITY, infinity_core::consts::dogma::ATTR_RECHARGE_RATE]
            .iter().all(|&attr| t.attribute(attr).is_some_and(|v| v > 100.0))).expect("ship with capacitor").type_id;
    let system = sde.map.systems().find(|row| row.security.is_some_and(|value| value > 0.0 && value < infinity_config::game().crimewatch.highsec_threshold))
        .expect("low-security system").solar_system_id;
    let f = fixture::create(&db, ship_type, module_type, system).await.unwrap();
    let world = World::new(db.clone(), sde, 1);
    let [_source, _target] = fixture::install_pair(&db, &world, system, f, ship_type).await;
    world.with(system, |s| crate::space::snapshot::facts_test_init(s, 8, 4)).await.unwrap();
    crate::services::tests::fixture::bind_cold(&world, system, ship_type, &[(f.source, f.ship), (f.target, f.victim)]).await;
    let security_before = crate::services::crimewatch::security_status(&db, f.source).await.unwrap();
    let rights_before: i64 = db.query_one("SELECT count(*)::bigint AS n FROM game.kill_rights WHERE from_id = $1 AND to_id = $2", &[&f.target, &f.source]).await.unwrap().get("n");
    ScrambleScene { db, world, system, f, module_type, effect, security_before, rights_before }
}

async fn finish_scene(scene: ScrambleScene) {
    use crate::services::combat::{self, tests::remote_repair_db as fixture};
    use crate::services::crimewatch::control;
    fixture::set_locked_target(scene.f.source, scene.f.victim, false);
    combat::state().active.remove(&scene.f.module);
    combat::state().activation_generation.remove(&scene.f.module);
    control::clear(&scene.db, &scene.world, scene.f.source).await.unwrap();
    control::clear(&scene.db, &scene.world, scene.f.target).await.unwrap();
    fixture::remove_pair(&scene.world, scene.system, scene.f).await;
    scene.world.flush_positions().await.unwrap();
    drop(scene.world);
    super::super::tests::fixture::cleanup_business_rows(&scene.db, scene.f).await;
    fixture::cleanup(&scene.db, scene.f).await.unwrap();
}


fn armed_cycle(scene: &ScrambleScene, illegal: bool) -> crate::services::effects::lifecycle::Cycle {
    use crate::services::combat::{self, ActiveModule, Ctx};
    use crate::services::effects::lifecycle::{ActivationOwner, Cycle, Module, NativeCombatGeneration};
    use infinity_core::consts::FLAG_FITTING_FIRST;
    use std::sync::atomic::AtomicBool;
    let stop = Arc::new(AtomicBool::new(false));
    combat::state().active.insert(scene.f.module, ActiveModule { char_id: scene.f.source, stop: stop.clone(), forced_inactive: false });
    combat::state().activation_generation.insert(scene.f.module, stop.clone());
    let (db, world, system, f) = (scene.db.clone(), scene.world.clone(), scene.system, scene.f);
    let (notify, _rx) = tokio::sync::mpsc::unbounded_channel();
    Cycle { cx: Ctx { db, world: world.clone(), notify, char_id: f.source, ship_id: f.ship, system_id: system },
        modules: vec![Module { id: f.module, type_id: scene.module_type, flag: FLAG_FITTING_FIRST }],
        presented_effect: scene.effect.id, effect: scene.effect.clone(), target: Some(f.victim), repeat: 1, stop: stop.clone(),
        owner: ActivationOwner { master: f.module, generation: stop, armed: true,
            combat_generations: vec![NativeCombatGeneration { module_id: f.module, generation: crate::space::targeting::next_generation(), sequence: 0 }],
            pending_combat: None, world: Arc::downgrade(&world), system },
        started: 0, charge_type: None, cycles: 0, duration_ms: 60_000.0, nominal_start: 0,
        other: None, repair_amount: 0.0, illegal, source_membership: None, target_type: None,
        inputs: crate::services::effects::parameters::CycleInputs::default() }
}


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn fitted_scramble_begin_records_one_illegal_offense() {
    use crate::services::combat::tests::remote_repair_db as fixture;
    use crate::services::crimewatch::control::{self, SafetyLevel};
    let scene = scramble_scene().await;
    control::set_safety(&scene.db, &scene.world, scene.f.source, SafetyLevel::None).await.unwrap();
    assert!(crate::services::crimewatch::classify(&scene.db, &scene.world, scene.system, scene.f.source, scene.f.target).await.unwrap());
    fixture::set_locked_target(scene.f.source, scene.f.victim, true);
    let before = crate::services::combat::groups_health::capacitor_snapshot(&scene.db, &scene.world, scene.system, scene.f.ship).await.unwrap().unwrap().level;
    let mut cycle = armed_cycle(&scene, true);
    cycle = crate::services::effects::tests::fixture::capture_cycle(cycle).await;
    let (owner, victim, module, world, system, db) = (scene.f.source, scene.f.victim, scene.f.module, scene.world.clone(), scene.system, scene.db.clone());
    let receipt = super::super::tests::fixture::fenced(owner, async {
        world.with(system, move |s| { let now = s.now_ms(); crate::services::effects::lifecycle::cycle_start(s, cycle, now); }).await.unwrap();
        let receipt = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let found = world.with(system, move |s| {
                    let retained = s.retained_crimes_for_owner(owner);
                    let projected = s.projections_on(victim).iter().any(|projection| projection.source.item_id() == module);
                    (retained, projected)
                }).await.unwrap();
                if found.0.len() == 1 && found.1 { break found.0.into_iter().next().unwrap(); }
                assert!(world.after(system, 100).await);
            }
        }).await.expect("one upserted receipt while the character row is held");
        assert!(crate::dao::progress::source(&db, "business", receipt.key()).await.unwrap().is_none(), "canonical row is absent while the character row is held");
        receipt
    }).await;
    let stored = super::super::tests::fixture::committed_row(&scene.db, receipt).await;
    assert_eq!(stored.kind, "CrimeAccepted");
    assert_eq!(stored.subject_character_id, Some(scene.f.source));
    let crate::lua::events::GameEvent::CrimeAccepted { aggressor, target_owner, .. } = &stored.event else { panic!("stored offense is not the accepted crime") };
    assert_eq!(*aggressor, scene.f.source);
    assert!(matches!(target_owner, crate::lua::events::combat::AcceptedOwner::Character { character, .. } if *character == scene.f.target));
    let after = crate::services::crimewatch::security_status(&scene.db, scene.f.source).await.unwrap();
    assert!(after < scene.security_before, "the accepted offense did not lower security once");
    let rights: i64 = scene.db.query_one("SELECT count(*)::bigint AS n FROM game.kill_rights WHERE from_id = $1 AND to_id = $2", &[&scene.f.target, &scene.f.source]).await.unwrap().get("n");
    assert_eq!(rights, scene.rights_before + 1, "the character target earned one kill right");
    assert!(crate::services::combat::groups_health::capacitor_snapshot(&scene.db, &scene.world, scene.system, scene.f.ship).await.unwrap().unwrap().level < before);
    finish_scene(scene).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn fitted_scramble_safety_refusal_spends_nothing() {
    use crate::services::combat::tests::remote_repair_db as fixture;
    use crate::services::crimewatch::control::{self, SafetyLevel};
    let scene = scramble_scene().await;
    control::set_safety(&scene.db, &scene.world, scene.f.source, SafetyLevel::Full).await.unwrap();
    fixture::set_locked_target(scene.f.source, scene.f.victim, true);
    let before = crate::services::combat::groups_health::capacitor_snapshot(&scene.db, &scene.world, scene.system, scene.f.ship).await.unwrap().unwrap().level;
    let mut cycle = armed_cycle(&scene, true);
    cycle = crate::services::effects::tests::fixture::capture_cycle(cycle).await;
    scene.world.with(scene.system, move |s| { let now = s.now_ms(); crate::services::effects::lifecycle::cycle_start(s, cycle, now); }).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let retired = { let state = crate::services::combat::state(); !state.active.contains_key(&scene.f.module) && !state.activation_generation.contains_key(&scene.f.module) };
            if retired { break; }
            assert!(scene.world.after(scene.system, 100).await);
        }
    }).await.expect("the refused activation retired through the production stop path");
    let (retained, projected) = scene.world.with(scene.system, move |s| (s.retained_crimes_for_owner(scene.f.source), !s.projections_on(scene.f.victim).is_empty())).await.unwrap();
    assert!(retained.is_empty(), "a refused admission leaves no receipt");
    assert!(!projected, "a refused admission leaves no projection");
    assert_eq!(crate::services::combat::groups_health::capacitor_snapshot(&scene.db, &scene.world, scene.system, scene.f.ship).await.unwrap().unwrap().level, before);
    assert_eq!(crate::services::crimewatch::security_status(&scene.db, scene.f.source).await.unwrap(), scene.security_before);
    let rights: i64 = scene.db.query_one("SELECT count(*)::bigint AS n FROM game.kill_rights WHERE from_id = $1 AND to_id = $2", &[&scene.f.target, &scene.f.source]).await.unwrap().get("n");
    assert_eq!(rights, scene.rights_before);
    let rows: i64 = scene.db.query_one("SELECT count(*)::bigint AS n FROM game.progress_events WHERE subject_character_id = $1 AND kind = 'CrimeAccepted'", &[&scene.f.source]).await.unwrap().get("n");
    assert_eq!(rows, 0);
    finish_scene(scene).await;
}
