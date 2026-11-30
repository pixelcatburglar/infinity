use super::*;
use std::{future::Future, sync::{Arc, atomic::AtomicBool}};
use std::task::Poll;
use crate::services::combat::{self, ActiveModule, Ctx, groups_health::capacitor_snapshot, groups_health::drain_capacitor};
use crate::services::tests::fixture::bind_cold;
use crate::services::effects::tests::fixture::{cleanup_business_rows, committed_row, fenced};
use infinity_core::consts::{CATEGORY_MODULE, CATEGORY_SHIP, FLAG_FITTING_FIRST, dogma::{ATTR_CAPACITOR_CAPACITY, ATTR_CAPACITOR_NEED, ATTR_CPU, ATTR_CPU_OUTPUT, ATTR_ENERGY_NEUTRALIZER_AMOUNT, ATTR_POWER, ATTR_POWER_OUTPUT, ATTR_RECHARGE_RATE}};
use infinity_core::messages::{MSG_CUSTOM_NOTIFY, effects::COMBAT_CAPACITY_FULL};
use marshal::Value;

async fn cycle(db: &crate::db::Db, world: &Arc<crate::space::World>, system: i64, fixture: crate::services::combat::tests::remote_repair_db::Fixture, effect: crate::services::effects::registry::Effect, module_type: i32, illegal: bool, notify: crate::space::NotifyTx) -> Cycle {
    let stop = Arc::new(AtomicBool::new(false));
    combat::state().active.insert(fixture.module, ActiveModule { char_id: fixture.source, stop: stop.clone(), forced_inactive: false });
    combat::state().activation_generation.insert(fixture.module, stop.clone());
    Cycle {
        cx: Ctx { db: db.clone(), world: world.clone(), notify, char_id: fixture.source, ship_id: fixture.ship, system_id: system },
        modules: vec![Module { id: fixture.module, type_id: module_type, flag: FLAG_FITTING_FIRST }],
        presented_effect: effect.id, effect, target: Some(fixture.victim), repeat: 1, stop: stop.clone(),
        owner: ActivationOwner { master: fixture.module, generation: stop, armed: true, combat_generations: vec![NativeCombatGeneration { module_id: fixture.module, generation: crate::space::targeting::next_generation(), sequence: 0 }], pending_combat: None, world: Arc::downgrade(world), system },
        started: 0, charge_type: None, cycles: 0, duration_ms: 1_000.0, nominal_start: 0, other: None, repair_amount: 0.0, illegal, source_membership: None, target_type: None, inputs: crate::services::effects::parameters::CycleInputs::default(),
    }
}

fn charge_delta(notice: &(String, Vec<Value>), item: i64) -> impl Iterator<Item = f64> + '_ {
    let changes = if notice.0 == "OnModuleAttributeChanges" {
        match notice.1.first() { Some(Value::List(changes)) => changes.as_slice(), _ => &[] }
    } else { &[] };
    changes.iter().filter_map(move |change| {
        let Value::Tuple(fields) = change else { return None };
        (fields.get(2).and_then(Value::as_int) == Some(item) && fields.get(3).and_then(Value::as_int) == Some(i64::from(infinity_core::consts::dogma::ATTR_CHARGE)))
            .then(|| fields.get(5).and_then(Value::as_float).zip(fields.get(6).and_then(Value::as_float)))
            .flatten().map(|(new, old)| old - new)
    })
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn fitted_capacitor_full_zero_and_lost_reply_keep_one_owner() {
    use crate::services::combat::tests::remote_repair_db as repair;
    tracing_subscriber::fmt().with_max_level(tracing::Level::WARN).with_test_writer().init();
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let (ship_type, module_type, effect) = sde.types.iter().filter(|hull| hull.published == Some(true) && hull.category_id == Some(CATEGORY_SHIP) && hull.attribute(ATTR_CAPACITOR_CAPACITY).is_some_and(|value| value > 0.0) && hull.attribute(ATTR_RECHARGE_RATE).is_some_and(|value| value > 0.0))
        .find_map(|hull| sde.types.iter().filter(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
            && ty.attribute(ATTR_CPU).zip(hull.fit_attribute(ATTR_CPU_OUTPUT)).is_some_and(|(need, out)| out >= need)
            && ty.attribute(ATTR_POWER).zip(hull.fit_attribute(ATTR_POWER_OUTPUT)).is_some_and(|(need, out)| out >= need))
            .find_map(|ty| ty.effects().iter().filter_map(|row| crate::services::effects::registry::resolve(&sde, row.effect_id)).find(|effect| effect.kind == EffectKind::Neutralizer && effect.has(crate::services::effects::registry::EffectFlag::Offensive)).map(|effect| (hull.type_id, ty.type_id, effect))))
        .expect("reachable offensive neutralizer");
    let system = sde.map.systems().find(|row| row.security.is_some_and(|value| value >= infinity_config::game().crimewatch.highsec_threshold)).expect("highsec").solar_system_id;
    let fixture = repair::create(&db, ship_type, module_type, system).await.unwrap();
    infinity_storage::dao::items::dogma::set_override(&db, fixture.module, ATTR_ENERGY_NEUTRALIZER_AMOUNT, 0.0).await.unwrap();
    infinity_storage::dao::items::dogma::set_override(&db, fixture.module, ATTR_CAPACITOR_NEED, 1.0).await.unwrap();
    let world = crate::space::World::new(db.clone(), sde, 1);
    let db2 = db.clone();
    let world2 = world.clone();
    let joined = tokio::spawn(async move {
        let (notify, mut notices) = tokio::sync::mpsc::unbounded_channel();
        let [_source_rx, mut victim_rx] = repair::install_pair(&db, &world, system, fixture, ship_type).await;
        repair::set_locked_target(fixture.source, fixture.victim, true);
        // Replay capacity is the key argument; the second argument only sizes checkpoint batches.
        world.with(system, |s| crate::space::snapshot::facts_test_init(s, 1, 1)).await.unwrap();
        bind_cold(&world, system, ship_type, &[(fixture.source, fixture.ship), (fixture.target, fixture.victim)]).await;
        crate::services::crimewatch::control::set_safety(&db, &world, fixture.source, crate::services::crimewatch::control::SafetyLevel::None).await.unwrap();
        let illegal = crate::services::crimewatch::classify(&db, &world, system, fixture.source, fixture.target).await.unwrap();
        let mut full = cycle(&db, &world, system, fixture, effect.clone(), module_type, illegal, notify.clone()).await;
        let held = super::combat_source::prepare_combat_source(&mut full, fixture.module, None).await.unwrap().expect("capacity token");
        full = crate::services::effects::tests::fixture::capture_cycle(full).await;
        let frame = full.inputs.frame.as_ref().expect("captured frame");
        let crate::services::effects::parameters::MasterPacket::Capacitor(packet) = &frame.packet else { panic!("neutralizer packet") };
        assert_eq!(packet.amount, 0.0);
        assert!(frame.discharge.is_finite() && frame.discharge > 0.0 && frame.discharge < frame.capacitor.0);
        let source_before = capacitor_snapshot(&db, &world, system, fixture.ship).await.unwrap().unwrap();
        let victim_condition = repair::condition(&world, system, fixture.victim).await.now;
        let victim_before = capacitor_snapshot(&db, &world, system, fixture.victim).await.unwrap().unwrap();
        super::cycle_begin_work(full).await;
        assert!(world.with(system, |_| ()).await.is_some());
        let notice = notices.try_recv().expect("capacity notice");
        assert_eq!(notice, ("OnRemoteMessage".into(), vec![Value::str(MSG_CUSTOM_NOTIFY), Value::Dict(vec![(Value::str("notify"), Value::unicode(COMBAT_CAPACITY_FULL))])]));
        assert!(crate::services::crimewatch::weapons_timer(fixture.source).is_none());
        assert!(!crate::services::crimewatch::retaliation_allowed(fixture.target, fixture.source, infinity_core::time::filetime_now()));
        assert_eq!(capacitor_snapshot(&db, &world, system, fixture.ship).await.unwrap().unwrap().level, source_before.level);
        assert_eq!(repair::condition(&world, system, fixture.victim).await.now, victim_condition);
        assert!(world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap().is_empty());
        drop(held);
        assert!(world.with(system, |_| ()).await.is_some());
        let mut seen = 0i64;
        for lost in [false, true] {
            let mut admitted = cycle(&db, &world, system, fixture, effect.clone(), module_type, illegal, notify.clone()).await;
            admitted = crate::services::effects::tests::fixture::capture_cycle(admitted).await;
            let frame = admitted.inputs.frame.as_ref().unwrap();
            assert!(frame.discharge.is_finite() && frame.discharge > 0.0 && frame.discharge < frame.capacitor.0);
            let cx = admitted.cx.clone();
            let effect_id = admitted.effect.id;
            let receipt = fenced(fixture.source, async {
                super::prepayment_gate(&cx, &mut admitted).await.unwrap();
                super::reserve_cycle_owners(&cx, &mut admitted).await.unwrap();
                let frame = admitted.inputs.frame.as_ref().unwrap();
                assert!(drain_capacitor(&cx, frame.capacitor.0, frame.capacitor.1, frame.discharge));
                let saved = admitted.inputs.members[0].pre_cost.as_ref().map(PreparedCombatAttempt::facts).expect("owner stays");
                let receipt = {
                    let mut pinned = std::pin::pin!(crate::services::effects::capacitor::start(&cx, &mut admitted));
                    for _ in 0..2 {
                        assert!(std::future::poll_fn(|cx| Poll::Ready(pinned.as_mut().poll(cx))).await.is_pending());
                        assert!(world.with(system, |_| ()).await.is_some());
                    }
                    let found = world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap();
                    assert_eq!(found.len(), 1);
                    let receipt = found.into_iter().next().unwrap();
                    assert!(receipt.disposition().is_none());
                    assert_eq!((receipt.source().activation, receipt.source().sequence), (saved.activation, saved.sequence));
                    assert_eq!((saved.entity.item_id, saved.entity.type_id, saved.entity.character_id, saved.actual_actor_character, saved.module_id, saved.effect_id), (fixture.ship, ship_type, Some(fixture.source), Some(fixture.source), Some(fixture.module), Some(effect_id)));
                    let crate::lua::events::GameEvent::CrimeAccepted { char_id, aggressor, source, target, module_id, effect_id: accepted_effect, target_owner, .. } = receipt.event() else { panic!("retained event") };
                    assert_eq!((*char_id, *aggressor, source.item_id, source.incarnation, target.item_id, *module_id, *accepted_effect), (fixture.source, fixture.source, fixture.ship, saved.entity.incarnation, fixture.victim, Some(fixture.module), Some(effect_id)));
                    assert!(matches!(target_owner, crate::lua::events::combat::AcceptedOwner::Character { character, .. } if *character == fixture.target));
                    assert!(crate::dao::progress::source(&db, "business", receipt.key()).await.unwrap().is_none());
                    if !lost { assert!(matches!(pinned.await, Ok(CycleOutcome::Continue))); }
                    receipt
                };
                assert!(crate::dao::progress::source(&db, "business", receipt.key()).await.unwrap().is_none());
                receipt
            }).await;
            eprintln!("capacitor round lost={lost} key={}", receipt.key());
            let stored = committed_row(&db, receipt).await;
            assert_eq!(stored.kind, "CrimeAccepted");
            seen += 1;
            assert_eq!(db.query_one("SELECT count(*)::bigint AS n FROM game.progress_events WHERE kind = 'CrimeAccepted' AND subject_character_id = $1", &[&fixture.source]).await.unwrap().get::<_, i64>("n"), seen);
            assert_eq!(repair::condition(&world, system, fixture.victim).await.now, victim_condition);
            assert_eq!(capacitor_snapshot(&db, &world, system, fixture.victim).await.unwrap().unwrap().level, victim_before.level);
            while let Ok(notice) = victim_rx.try_recv() {
                for delta in charge_delta(&notice, fixture.victim) { assert_eq!(delta, 0.0); }
            }
            let mut source_delta = 0.0;
            while let Ok(notice) = notices.try_recv() {
                source_delta += charge_delta(&notice, fixture.ship).sum::<f64>();
            }
            assert_eq!(source_delta, admitted.inputs.frame.as_ref().unwrap().discharge);
            drop(admitted);
            assert!(world.with(system, |_| ()).await.is_some());
        }
    }).await;
    repair::set_locked_target(fixture.source, fixture.victim, false);
    combat::state().active.remove(&fixture.module);
    combat::state().activation_generation.remove(&fixture.module);
    crate::services::crimewatch::control::clear(&db2, &world2, fixture.source).await.unwrap();
    crate::services::crimewatch::control::clear(&db2, &world2, fixture.target).await.unwrap();
    repair::remove_pair(&world2, system, fixture).await;
    world2.flush_positions().await.unwrap();
    cleanup_business_rows(&db2, fixture).await;
    repair::cleanup(&db2, fixture).await.unwrap();
    joined.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn burst_original_union_owns_each_victim_and_never_reuses_slots() {
    use crate::services::combat::tests::remote_repair_db as repair;

    async fn count_events(db: &crate::db::Db, owner: i64) -> i64 {
        db.query_one("SELECT count(*)::bigint AS n FROM game.progress_events WHERE kind = 'CrimeAccepted' AND subject_character_id = $1", &[&owner])
            .await.unwrap().get::<_, i64>("n")
    }
    fn target_of(event: &crate::lua::events::GameEvent) -> Option<i64> {
        match event {
            crate::lua::events::GameEvent::CrimeAccepted { target, .. } => Some(target.item_id),
            _ => None,
        }
    }
    async fn add_free(db: &crate::db::Db, world: &Arc<crate::space::World>, system: i64, owner: i64, ship: i64, ship_type: i32, x: f64) {
        crate::services::effects::tests::fixture::admit(db, world, system,
            crate::services::effects::tests::fixture::ball(ship, ship_type, owner, None, x)).await;
        crate::services::tests::fixture::bind_cold(world, system, ship_type, &[(owner, ship)]).await;
    }
    async fn add_npc(world: &Arc<crate::space::World>, system: i64, id: i64, ship_type: i32, owner: i64, x: f64, cloak: u8) {
        let mut ball = crate::services::effects::tests::fixture::ball(id, ship_type, owner, None, x);
        ball.cloak = cloak;
        world.add_ship(system, ball).await.expect("add transient target");
        assert!(world.with(system, move |s| s.add_npc(id, crate::space::NpcBrain::new(None,
            crate::space::NpcConfig { fly_range: 1.0, aggro_range: 0.0, rate_of_fire_ms: 1e9,
                scan_resolution: 1.0, repairs: (0.0, 0.0, 1000.0) },
            std::sync::Arc::new(|_, _| Some(Box::pin(async {})))))).await.expect("admit transient target"));
        crate::services::tests::fixture::bind_cold(world, system, ship_type, &[(owner, id)]).await;
    }

    const NPC_1: i64 = 9_000_000_000_001;
    const NPC_BOUNDARY: i64 = 9_000_000_000_002;
    const NPC_CLOAK: i64 = 9_000_000_000_003;
    const NPC_FAR: i64 = 9_000_000_000_004;

    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let (ship_type, module_type, effect) = sde.types.iter()
        .filter(|hull| hull.published == Some(true) && hull.category_id == Some(CATEGORY_SHIP)
            && hull.attribute(ATTR_CAPACITOR_CAPACITY).is_some_and(|value| value > 0.0)
            && hull.attribute(ATTR_RECHARGE_RATE).is_some_and(|value| value > 0.0))
        .find_map(|hull| sde.types.iter().filter(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
            && ty.attribute(ATTR_CPU).zip(hull.fit_attribute(ATTR_CPU_OUTPUT)).is_some_and(|(need, out)| out >= need)
            && ty.attribute(ATTR_POWER).zip(hull.fit_attribute(ATTR_POWER_OUTPUT)).is_some_and(|(need, out)| out >= need))
            .find_map(|ty| ty.effects().iter().filter_map(|row| crate::services::effects::registry::resolve(&sde, row.effect_id))
                .find(|effect| effect.kind == EffectKind::BurstJammer)
                .map(|effect| (hull.type_id, ty.type_id, effect))))
        .expect("reachable published burst module");
    let system = sde.map.systems().find(|row| row.security.is_some_and(|value| value >= infinity_config::game().crimewatch.highsec_threshold)).expect("highsec").solar_system_id;
    let fixture = repair::create(&db, ship_type, module_type, system).await.unwrap();
    // Real fitted values: a payable capacitor cycle, a ten-metre surface footprint and a guaranteed admitted miss.
    infinity_storage::dao::items::dogma::set_override(&db, fixture.module, ATTR_CAPACITOR_NEED, 1.0).await.unwrap();
    if let Some(attribute) = effect.attribute(crate::services::effects::registry::EffectAttribute::Discharge) {
        infinity_storage::dao::items::dogma::set_override(&db, fixture.module, attribute, 1.0).await.unwrap();
    }
    infinity_storage::dao::items::dogma::set_override(&db, fixture.module, crate::services::effects::ecm::BURST_RANGE, 10.0).await.unwrap();
    for attribute in crate::services::effects::ecm::JAM_STRENGTH {
        infinity_storage::dao::items::dogma::set_override(&db, fixture.module, attribute, 0.0).await.unwrap();
    }
    let t2 = crate::services::effects::tests::fixture::item(&db, ship_type, fixture.target, system, 0, 1, true, false).await.unwrap();
    let newcomer = crate::services::effects::tests::fixture::item(&db, ship_type, fixture.target, system, 0, 1, true, false).await.unwrap();
    let world = crate::space::World::new(db.clone(), sde, 1);
    let db2 = db.clone();
    let world2 = world.clone();
    let joined = tokio::spawn(async move {
        let [_source_rx, _victim_rx] = repair::install_pair(&db, &world, system, fixture, ship_type).await;
        crate::services::tests::fixture::bind_cold(&world, system, ship_type,
            &[(fixture.source, fixture.ship), (fixture.target, fixture.victim)]).await;
        world.with(system, |s| crate::space::snapshot::facts_test_init(s, 8, 4)).await.unwrap();
        add_free(&db, &world, system, fixture.target, t2, ship_type, 4.0).await;
        let npc_corp = world.sde().npc_corporations.iter().next().expect("npc corporation").corporation_id;
        add_npc(&world, system, NPC_1, ship_type, npc_corp, 6.0, 0).await;
        add_npc(&world, system, NPC_BOUNDARY, ship_type, npc_corp, 12.0, 0).await;
        add_npc(&world, system, NPC_CLOAK, ship_type, npc_corp, 8.0, 1).await;
        add_npc(&world, system, NPC_FAR, ship_type, npc_corp, 12.25, 0).await;
        let t2_condition = repair::condition(&world, system, t2).await.now;
        let t1_condition = repair::condition(&world, system, fixture.victim).await.now;
        let source_level = capacitor_snapshot(&db, &world, system, fixture.ship).await.unwrap().unwrap().level;
        let events_before = count_events(&db, fixture.source).await;
        let (notify, mut notices) = tokio::sync::mpsc::unbounded_channel();
        let mut cycle = crate::services::effects::tests::fixture::capture_cycle(
            cycle(&db, &world, system, fixture, effect.clone(), module_type, false, notify).await).await;
        let cx = cycle.cx.clone();
        let selected_ids: Vec<i64> = cycle.inputs.members[0].selected.iter().map(|entry| entry.0).collect();
        assert_eq!(selected_ids, vec![fixture.victim, t2, NPC_1, NPC_BOUNDARY], "the real selector keeps the sorted eligible union");
        assert!(!selected_ids.contains(&fixture.ship) && !selected_ids.contains(&NPC_CLOAK)
            && !selected_ids.contains(&NPC_FAR) && !selected_ids.contains(&newcomer));
        for entry in &cycle.inputs.members[0].selected {
            let id = entry.0;
            let membership = world.with(system, move |s| s.combat_membership_generation(id)).await.flatten();
            assert_eq!(entry.2, membership, "the capture binds the live membership");
        }
        {
            let frame = cycle.inputs.frame.as_ref().expect("captured burst frame");
            let crate::services::effects::parameters::MasterPacket::Ecm(packet) = &frame.packet else { panic!("burst carries the master ecm packet") };
            assert_eq!(packet.ranges.optimal, 10.0);
            assert!(frame.discharge > 0.0 && frame.discharge < frame.capacitor.0);
        }
        for level in [crate::services::crimewatch::control::SafetyLevel::Full, crate::services::crimewatch::control::SafetyLevel::Partial] {
            crate::services::crimewatch::control::set_safety(&db, &world, fixture.source, level).await.unwrap();
            assert!(super::prepayment_gate(&cx, &mut cycle).await.is_err(), "restrictive safety refuses the unsafe union before cost");
            assert_eq!(cycle.inputs.members[0].selected.iter().map(|entry| entry.0).collect::<Vec<_>>(), selected_ids);
            assert!(cycle.inputs.members[0].pre_cost.is_none());
            assert!(world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap().is_empty());
            assert_eq!(capacitor_snapshot(&db, &world, system, fixture.ship).await.unwrap().unwrap().level, source_level);
            assert_eq!(repair::condition(&world, system, fixture.victim).await.now, t1_condition);
            assert_eq!(repair::condition(&world, system, t2).await.now, t2_condition);
            assert!(!combat::jamming::is_jammed(t2, infinity_core::time::now_ms()));
            assert_eq!(count_events(&db, fixture.source).await, events_before);
        }
        crate::services::crimewatch::control::set_safety(&db, &world, fixture.source, crate::services::crimewatch::control::SafetyLevel::None).await.unwrap();
        super::prepayment_gate(&cx, &mut cycle).await.unwrap();
        assert_eq!(cycle.inputs.members[0].selected.iter().map(|entry| entry.0).collect::<Vec<_>>(), selected_ids);
        super::reserve_cycle_owners(&cx, &mut cycle).await.unwrap();
        let first = cycle.inputs.members[0].pre_cost.as_ref().expect("shared burst owner").facts();
        let retained = world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap();
        assert_eq!(retained.len(), 2, "only the two player-owned selected victims owe");
        assert!(!retained.iter().any(|receipt| [NPC_1, NPC_BOUNDARY, NPC_CLOAK, NPC_FAR].contains(&target_of(receipt.event()).unwrap_or_default())));
        let t1_receipt = retained.iter().find(|receipt| target_of(receipt.event()) == Some(fixture.victim)).cloned().expect("first selected receipt");
        let t2_receipt = retained.iter().find(|receipt| target_of(receipt.event()) == Some(t2)).cloned().expect("later selected receipt");
        let t1_key = t1_receipt.key().to_owned();
        let t2_key = t2_receipt.key().to_owned();
        let t2_event = t2_receipt.event().clone();
        let first_incarnation = match &t2_event {
            crate::lua::events::GameEvent::CrimeAccepted { settlement, target, .. } => {
                assert_eq!((settlement.sequence, target.item_id), (first.sequence, t2));
                settlement.target_incarnation
            }
            _ => panic!("crime accepted event"),
        };
        assert_eq!(t2_receipt.source().activation, first.activation);
        assert_eq!(t2_receipt.source().sequence, first.sequence);
        let first_discharge = {
            let frame = cycle.inputs.frame.as_ref().expect("captured burst frame");
            let discharge = frame.discharge;
            assert!(discharge > 0.0 && discharge < frame.capacitor.0);
            assert!(drain_capacitor(&cx, frame.capacitor.0, frame.capacitor.1, discharge));
            discharge
        };

        world.remove_ball(system, fixture.victim).await.expect("the first selected body is removed");
        add_free(&db, &world, system, fixture.target, newcomer, ship_type, 8.0).await;
        let would_select = {
            let inputs = {
                let frame = cycle.inputs.frame.as_ref().expect("captured burst frame");
                let crate::services::effects::parameters::MasterPacket::Ecm(inputs) = &frame.packet else { panic!("burst carries the master ecm packet") };
                crate::services::effects::parameters::EcmInputs {
                    source_type: inputs.source_type, ranges: inputs.ranges, strengths: inputs.strengths,
                    duration_ms: inputs.duration_ms, projection_revision: inputs.projection_revision,
                    owner_projection: inputs.owner_projection, resistance_attribute: inputs.resistance_attribute,
                }
            };
            world.with(system, move |s| crate::services::effects::ecm::burst_selection(s, fixture.ship, &inputs)).await.unwrap()
        };
        assert!(would_select.iter().any(|entry| entry.0 == newcomer), "the live selector includes the newcomer inside the footprint");
        let newcomer_condition = repair::condition(&world, system, newcomer).await.now;
        let selected_before_start: Vec<i64> = cycle.inputs.members[0].selected.iter().map(|entry| entry.0).collect();
        assert_eq!(selected_before_start, selected_ids, "the newcomer does not replace the frozen original selection");
        assert!(matches!(crate::services::effects::ecm::start(&cx, &mut cycle).await.unwrap(), CycleOutcome::Continue));
        assert!(world.with(system, |_| ()).await.is_some());
        assert_eq!(t1_receipt.disposition(), Some(crate::services::crimewatch::law::CrimeDisposition::Aborted));
        assert!(crate::dao::progress::source(&db, "business", &t1_key).await.unwrap().is_none());
        let stored = committed_row(&db, t2_receipt.clone()).await;
        assert_eq!((stored.source_key.as_str(), stored.event.clone()), (t2_key.as_str(), t2_event.clone()));
        assert_eq!(count_events(&db, fixture.source).await, events_before + 1);
        let left = world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap();
        assert!(left.iter().all(|receipt| receipt.disposition().is_some()));
        assert!(!left.iter().any(|receipt| target_of(receipt.event()) == Some(newcomer)), "the newcomer owns no receipt");
        assert!(!combat::jamming::is_jammed(t2, infinity_core::time::now_ms()));
        assert_eq!(repair::condition(&world, system, t2).await.now, t2_condition);
        assert_eq!(repair::condition(&world, system, newcomer).await.now, newcomer_condition);
        assert_eq!(t2_receipt.disposition(), Some(crate::services::crimewatch::law::CrimeDisposition::Committed));
        let mut paid = 0.0;
        while let Ok(notice) = notices.try_recv() { paid += charge_delta(&notice, fixture.ship).sum::<f64>(); }
        assert_eq!(paid, first_discharge, "the first real round pays its capacitor");
        world.remove_ball(system, newcomer).await.expect("the newcomer leaves before the next capture");

        world.remove_ball(system, t2).await.expect("the second body is replaced");
        add_free(&db, &world, system, fixture.target, t2, ship_type, 4.0).await;
        let mut cycle = crate::services::effects::tests::fixture::capture_cycle(cycle).await;
        let second_ids: Vec<i64> = cycle.inputs.members[0].selected.iter().map(|entry| entry.0).collect();
        assert_eq!(second_ids, vec![t2, NPC_1, NPC_BOUNDARY]);
        assert!(super::prepayment_gate(&cx, &mut cycle).await.is_ok());
        super::reserve_cycle_owners(&cx, &mut cycle).await.unwrap();
        let second = cycle.inputs.members[0].pre_cost.as_ref().expect("fresh burst owner").facts();
        assert_eq!(second.activation, first.activation);
        assert_eq!(second.sequence, first.sequence + 1);
        let retained = world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap();
        let second_receipt = retained.iter().find(|receipt| target_of(receipt.event()) == Some(t2)).cloned().expect("next round receipt");
        assert_ne!(second_receipt.key(), t2_key);
        let second_incarnation = match second_receipt.event() {
            crate::lua::events::GameEvent::CrimeAccepted { settlement, .. } => settlement.target_incarnation,
            _ => panic!("crime accepted event"),
        };
        assert_ne!(second_incarnation, first_incarnation);
        {
            let frame = cycle.inputs.frame.as_ref().unwrap();
            assert!(drain_capacitor(&cx, frame.capacitor.0, frame.capacitor.1, frame.discharge));
        }
        assert!(matches!(crate::services::effects::ecm::start(&cx, &mut cycle).await.unwrap(), CycleOutcome::Continue));
        let second_stored = committed_row(&db, second_receipt.clone()).await;
        assert_eq!((second_stored.source_key.as_str(), second_stored.event.clone()), (second_receipt.key(), second_receipt.event().clone()));
        assert_eq!(count_events(&db, fixture.source).await, events_before + 2);
        let old = crate::dao::progress::source(&db, "business", &t2_key).await.unwrap().expect("first round row survives");
        assert_eq!(old.event, t2_event);

        let mut cycle = crate::services::effects::tests::fixture::capture_cycle(cycle).await;
        let unpaid_ids: Vec<i64> = cycle.inputs.members[0].selected.iter().map(|entry| entry.0).collect();
        assert_eq!(unpaid_ids, vec![t2, NPC_1, NPC_BOUNDARY]);
        assert!(super::prepayment_gate(&cx, &mut cycle).await.is_ok());
        super::reserve_cycle_owners(&cx, &mut cycle).await.unwrap();
        let unpaid = cycle.inputs.members[0].pre_cost.as_ref().expect("unpaid owner").facts();
        assert_eq!(unpaid.sequence, second.sequence + 1);
        let retained = world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap();
        let unpaid_receipt = retained.iter().find(|receipt| target_of(receipt.event()) == Some(t2)).cloned().expect("unpaid receipt");
        let attempt = cycle.inputs.members[0].take_pre_cost().expect("unpaid owner token");
        drop(attempt);
        assert!(world.with(system, |_| ()).await.is_some());
        assert_eq!(unpaid_receipt.disposition(), Some(crate::services::crimewatch::law::CrimeDisposition::Aborted));
        assert!(crate::dao::progress::source(&db, "business", unpaid_receipt.key()).await.unwrap().is_none());
        assert_eq!(count_events(&db, fixture.source).await, events_before + 2);
        assert!(world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap().is_empty());

        for id in [t2, newcomer, NPC_1, NPC_BOUNDARY, NPC_CLOAK, NPC_FAR] {
            let _ = world.remove_ball(system, id).await;
        }
        assert!(world.with(system, |_| ()).await.is_some());
        crate::services::crimewatch::control::set_safety(&db, &world, fixture.source, crate::services::crimewatch::control::SafetyLevel::None).await.unwrap();
        let mut cycle = crate::services::effects::tests::fixture::capture_cycle(cycle).await;
        assert!(cycle.inputs.members[0].selected.is_empty(), "an empty valid burst union is not a future-region policy");
        assert!(super::prepayment_gate(&cx, &mut cycle).await.is_ok());
        super::reserve_cycle_owners(&cx, &mut cycle).await.unwrap();
        let empty = cycle.inputs.members[0].pre_cost.as_ref().expect("empty pulse still owns its source").facts();
        assert_eq!(empty.sequence, unpaid.sequence + 1);
        {
            // Burst has no charge or fuel cost; capacitor is its only cycle payment.
            let frame = cycle.inputs.frame.as_ref().unwrap();
            assert!(frame.discharge > 0.0 && drain_capacitor(&cx, frame.capacitor.0, frame.capacitor.1, frame.discharge));
        }
        assert!(matches!(crate::services::effects::ecm::start(&cx, &mut cycle).await.unwrap(), CycleOutcome::Continue));
        assert!(world.with(system, |_| ()).await.is_some());
        assert_eq!(count_events(&db, fixture.source).await, events_before + 2);
        assert!(world.with(system, move |s| s.retained_crimes_for_owner(fixture.source)).await.unwrap().is_empty());
    }).await;
    repair::set_locked_target(fixture.source, fixture.victim, false);
    combat::state().active.remove(&fixture.module);
    combat::state().activation_generation.remove(&fixture.module);
    crate::services::crimewatch::control::clear(&db2, &world2, fixture.source).await.unwrap();
    crate::services::crimewatch::control::clear(&db2, &world2, fixture.target).await.unwrap();
    for id in [t2, newcomer, NPC_1, NPC_BOUNDARY, NPC_CLOAK, NPC_FAR] {
        let _ = world2.remove_ball(system, id).await;
    }
    repair::remove_pair(&world2, system, fixture).await;
    world2.flush_positions().await.unwrap();
    cleanup_business_rows(&db2, fixture).await;
    db2.execute("DELETE FROM game.items WHERE item_id = ANY($1)", &[&&[t2, newcomer][..]]).await.unwrap();
    repair::cleanup(&db2, fixture).await.unwrap();
    joined.unwrap();
}
use crate::services::effects::space_source::PreparedCombatAttempt;
