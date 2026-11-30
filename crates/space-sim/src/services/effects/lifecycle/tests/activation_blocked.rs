//! Collection 59 lands on the ship and withdraws the running smartbomb whose
//! required skill it selects. The unmatched armor repair keeps running.
//! A separate piloted scrambler withdraws a running microwarpdrive on another
//! ship and leaves that ship's unmatched armor repair running.
use std::sync::atomic::Ordering;
use infinity_core::consts::dogma::{ATTR_ACTIVATION_BLOCKED, ATTR_REQUIRED_SKILLS, EFFECT_ARMOR_REPAIR, EFFECT_EMP_WAVE};
use crate::services::effects::tests::fixture::{self, InSpace};

fn requires_skill(data: &infinity_sde::types::TypeData, skills: &[i32]) -> bool {
    ATTR_REQUIRED_SKILLS.iter().filter_map(|attribute| data.fit_attribute(*attribute)).any(|value| skills.contains(&(value as i32)) && value > 0.0)
}

fn scram_selects(data: &infinity_sde::types::TypeData, modifiers: &[infinity_sde::dogma::Modifier]) -> bool {
    modifiers.iter().filter(|modifier| modifier.domain == "targetID" && modifier.modified == ATTR_ACTIVATION_BLOCKED).any(|modifier| match modifier.func.as_str() {
        "LocationGroupModifier" => modifier.group.is_some_and(|group| data.group_id == Some(group)),
        "LocationRequiredSkillModifier" => modifier.skill.is_some_and(|skill| skill > 0 && requires_skill(data, &[skill])),
        _ => false,
    })
}

async fn wait_fitted_active(world: &crate::space::World, system: i64, ship: i64, modules: &[(i64, std::sync::Arc<std::sync::atomic::AtomicBool>)]) {
    for _ in 0..50 {
        let ids: Vec<i64> = modules.iter().map(|(module, _)| *module).collect();
        let states = world.with(system, move |s| s.resident_fit(ship, |fit, _| ids.iter().map(|module| fit.dogma.module_state(*module)).collect::<Vec<_>>())).await.flatten();
        let ready = states.is_some_and(|states| states.iter().all(|state| *state == Some((true, true)))
            && modules.iter().all(|(module, generation)| crate::services::combat::state().active.get(module).is_some_and(|active| !active.forced_inactive && std::sync::Arc::ptr_eq(&active.stop, generation))));
        if ready { return; }
        assert!(world.after(system, 100).await, "actor stopped before fitted active");
    }
    panic!("accepted generation did not become fitted active");
}
/// The captured generation was forced. A canonical stop may remove its
/// active entry; any surviving entry must be that same generation and forced
/// inactive. Absence is not success by itself.
fn assert_original_generation_terminal(module: i64, generation: &std::sync::Arc<std::sync::atomic::AtomicBool>) {
    assert!(generation.load(Ordering::Relaxed), "the original generation was not forced");
    let state = crate::services::combat::state();
    assert!(state.active.get(&module).is_none_or(|active| std::sync::Arc::ptr_eq(&active.stop, generation) && active.forced_inactive));
}


async fn finish(db: &crate::db::Db, first: InSpace, second: Option<InSpace>, result: std::thread::Result<()>) {
    let mut failure = result.err();
    for space in [Some(first), second].into_iter().flatten() {
        if let Err(panic) = crate::tests::catch_scenario(fixture::teardown(db, space)).await {
            failure = Some(failure.unwrap_or(panic));
        }
    }
    if let Some(panic) = failure { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn real_runtime_blocks_the_selected_module_and_leaves_repair_running() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let collection = sde.dbuffs.get(59).expect("collection 59");
    let skills = collection.modifiers.iter().filter(|row| row.modifier.modified == ATTR_ACTIVATION_BLOCKED && row.modifier.func == "LocationRequiredSkillModifier").filter_map(|row| row.modifier.skill.filter(|skill| *skill > 0)).collect::<Vec<_>>();
    assert!(!skills.is_empty(), "collection 59 required skills");
    let smartbomb = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(infinity_core::consts::CATEGORY_MODULE) && ty.effects().iter().any(|row| row.effect_id == EFFECT_EMP_WAVE)).expect("published EMP smartbomb");
    assert!(requires_skill(smartbomb, &skills), "EMP smartbomb required skill is not selected by collection 59: {skills:?}");
    let repair = sde.types.iter().find(|ty| ty.published == Some(true) && ty.effects().iter().any(|row| row.effect_id == EFFECT_ARMOR_REPAIR)).expect("armor repair");
    assert!(!requires_skill(repair, &skills), "armor repair is selected by collection 59");
    let repair_flag = crate::services::effects::fitting::rack(&sde.types, repair.type_id).map(|(_, _, first)| first + 1).expect("repair rack");
    let extra = [crate::services::tests::fixture::ShipItemSpec { type_id: repair.type_id, flag_id: repair_flag, quantity: 1, singleton: true, online: true, attributes: &[] }];
    let duration = sde.dogma.effect(EFFECT_EMP_WAVE).and_then(|effect| effect.duration_attribute_id).expect("smartbomb duration");
    let mut space = fixture::in_space(&db, &sde, smartbomb.type_id, EFFECT_EMP_WAVE, &[(duration, fixture::DURATION_MS)], &extra, None, None).await;
    let body = async {
        let name = fixture::effect_name(&sde, EFFECT_EMP_WAVE);
        let selected_args = fixture::activate_args(&space, &name);
        let repair_name = fixture::effect_name(&sde, EFFECT_ARMOR_REPAIR);
        let repair_module = space.fixture.items[1];
        let repair_args = [marshal::Value::Int(repair_module), marshal::Value::str(&repair_name), marshal::Value::None, marshal::Value::Int(100)];
        fixture::dogma_call(&mut space.client, "Activate", &selected_args).await.expect("activate smartbomb");
        fixture::dogma_call(&mut space.client, "Activate", &repair_args).await.expect("activate repair");
        let selected_generation = crate::services::combat::state().active.get(&space.module).filter(|active| !active.forced_inactive).map(|active| active.stop.clone()).expect("smartbomb generation");
        let repair_generation = crate::services::combat::state().active.get(&repair_module).filter(|active| !active.forced_inactive).map(|active| active.stop.clone()).expect("repair generation");
        let (ship, module, system) = (space.fixture.ship, space.module, space.system);
        wait_fitted_active(&space.client.world, system, ship, &[(module, selected_generation.clone()), (repair_module, repair_generation.clone())]).await;
        let accepted = space.client.world.with(system, move |s| s.land_runtime_inputs(&[crate::space::dbuff::TimedRuntimeInput {
            receiver: infinity_dogma::runtime::RuntimeReceiverKey::Ship(ship), collection_id: 59,
            source: infinity_dogma::runtime::RuntimeSourceKey { producer: infinity_dogma::runtime::PANIC_NAMESPACE, source_id: module, incarnation: 1 },
            value: 1.0, expires_at_ms: s.now_ms().saturating_add(60_000),
        }])).await.unwrap();
        assert_eq!(accepted, 1);
        assert!(fixture::fitted_attr(&mut space.client, module, ATTR_ACTIVATION_BLOCKED).await > 0.0);
        assert!(fixture::fitted_attr(&mut space.client, repair_module, ATTR_ACTIVATION_BLOCKED).await <= 0.0);
        let (selected_after, repair_after) = space.client.world.with(system, move |s| s.resident_fit(ship, |fit, _| (fit.dogma.module_state(module), fit.dogma.module_state(repair_module)))).await.flatten().expect("states after publication");
        assert_eq!(selected_after, Some((true, false)));
        assert_eq!(repair_after, Some((true, true)));
        assert_original_generation_terminal(module, &selected_generation);
        assert!(!repair_generation.load(Ordering::Relaxed) && crate::services::combat::state().active.get(&repair_module).is_some_and(|active| !active.forced_inactive && std::sync::Arc::ptr_eq(&active.stop, &repair_generation)));
    };
    let result = crate::tests::catch_scenario(body).await;
    finish(&db, space, None, result).await;
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn real_projection_blocks_only_the_selected_generation() {
    use infinity_core::consts::dogma::{EFFECT_MICROWARPDRIVE, EFFECT_WARP_SCRAMBLE};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let scram_effect = sde.dogma.effect(EFFECT_WARP_SCRAMBLE).expect("scramble");
    let selectors = scram_effect.modifiers();
    assert!(selectors.iter().any(|modifier| modifier.domain == "targetID" && modifier.modified == ATTR_ACTIVATION_BLOCKED && matches!(modifier.func.as_str(), "LocationGroupModifier" | "LocationRequiredSkillModifier")), "scramble has no loaded module selector for 1349");
    let mwd = sde.types.iter().find(|ty| ty.published == Some(true) && ty.effects().iter().any(|row| row.effect_id == EFFECT_MICROWARPDRIVE) && scram_selects(ty, &selectors)).expect("published MWD selected by the scrambler");
    let repair = sde.types.iter().find(|ty| ty.published == Some(true) && ty.effects().iter().any(|row| row.effect_id == EFFECT_ARMOR_REPAIR) && !scram_selects(ty, &selectors)).expect("armor repair outside the scrambler selector");
    let scram = sde.types.iter().find(|ty| ty.published == Some(true) && ty.effects().iter().any(|row| row.effect_id == EFFECT_WARP_SCRAMBLE)).expect("published scrambler");
    let repair_flag = crate::services::effects::fitting::rack(&sde.types, repair.type_id).map(|(_, _, first)| first + 1).expect("repair rack");
    let extra = [crate::services::tests::fixture::ShipItemSpec { type_id: repair.type_id, flag_id: repair_flag, quantity: 1, singleton: true, online: true, attributes: &[] }];
    let mwd_duration = sde.dogma.effect(EFFECT_MICROWARPDRIVE).and_then(|effect| effect.duration_attribute_id).expect("mwd duration");
    let mut receiver = fixture::in_space(&db, &sde, mwd.type_id, EFFECT_MICROWARPDRIVE, &[(mwd_duration, fixture::DURATION_MS)], &extra, None, None).await;
    let scram_duration = scram_effect.duration_attribute_id.expect("scram duration");
    let mut source = None;
    let (world, system) = (receiver.client.world.clone(), receiver.system);
    let body = async {
        source = Some(fixture::in_space(&db, &sde, scram.type_id, EFFECT_WARP_SCRAMBLE, &[(scram_duration, fixture::DURATION_MS)], &[], None, Some(&world)).await);
        let source = source.as_mut().expect("source fixture");
        let (receiver_ship, source_ship) = (receiver.fixture.ship, source.fixture.ship);
        let position = world.with(system, move |s| {
            let receiver_pos = s.sample_position(receiver_ship)?;
            let radius = s.ball(receiver_ship)?.radius + s.ball(source_ship)?.radius;
            let position = [receiver_pos[0] + f64::from(radius) + 1.0, receiver_pos[1], receiver_pos[2]];
            (s.ball(source_ship).is_some() && position.iter().all(|value| value.is_finite())).then(|| {
                s.set_ball_position(source_ship, position, |_, _| true);
                position
            })
        }).await.flatten().expect("source placement queued");
        assert!(world.after(system, 1_100).await, "actor stopped before placement");
        let moved = world.ball(system, source_ship).await.expect("source ball").pos;
        assert!(crate::space::dist(moved, position) < 1.0, "source was not placed beside the receiver");
        let mwd_name = fixture::effect_name(&sde, EFFECT_MICROWARPDRIVE);
        let mwd_args = fixture::activate_args(&receiver, &mwd_name);
        let repair_name = fixture::effect_name(&sde, EFFECT_ARMOR_REPAIR);
        let repair_module = receiver.fixture.items[1];
        let repair_args = [marshal::Value::Int(repair_module), marshal::Value::str(&repair_name), marshal::Value::None, marshal::Value::Int(100)];
        fixture::dogma_call(&mut receiver.client, "Activate", &mwd_args).await.expect("activate mwd");
        fixture::dogma_call(&mut receiver.client, "Activate", &repair_args).await.expect("activate repair");
        let mwd_generation = crate::services::combat::state().active.get(&receiver.module).filter(|active| !active.forced_inactive).map(|active| active.stop.clone()).expect("mwd generation");
        let repair_generation = crate::services::combat::state().active.get(&repair_module).filter(|active| !active.forced_inactive).map(|active| active.stop.clone()).expect("repair generation");
        wait_fitted_active(&world, system, receiver_ship, &[(receiver.module, mwd_generation.clone()), (repair_module, repair_generation.clone())]).await;
        let cx = crate::services::combat::Ctx { db: db.clone(), world: world.clone(), notify: source.client.notify_tx.clone(), char_id: source.fixture.character, ship_id: source_ship, system_id: system };
        crate::services::combat::targeting_charges::add_target_ctx(&cx, receiver_ship, false).await.expect("lock request");
        let mut locked = false;
        for _ in 0..300 {
            if crate::services::combat::targeting_charges::targets_of(source.fixture.character).contains(&receiver_ship) { locked = true; break; }
            assert!(world.after(system, 100).await, "actor stopped while locking");
        }
        assert!(locked, "receiver lock did not complete");
        let scram_name = fixture::effect_name(&sde, EFFECT_WARP_SCRAMBLE);
        let scram_args = [marshal::Value::Int(source.module), marshal::Value::str(&scram_name), marshal::Value::Int(receiver_ship), marshal::Value::Int(100)];
        fixture::dogma_call(&mut source.client, "Activate", &scram_args).await.expect("activate scram");
        for _ in 0..50 {
            if fixture::fitted_attr(&mut receiver.client, receiver.module, ATTR_ACTIVATION_BLOCKED).await > 0.0 { break; }
            assert!(world.after(system, 100).await, "actor stopped before projection");
        }
        assert!(fixture::fitted_attr(&mut receiver.client, receiver.module, ATTR_ACTIVATION_BLOCKED).await > 0.0);
        assert!(fixture::fitted_attr(&mut receiver.client, repair_module, ATTR_ACTIVATION_BLOCKED).await <= 0.0);
        let (mwd_module, source_module) = (receiver.module, source.module);
        let (mwd_after, repair_after) = world.with(system, move |s| s.resident_fit(receiver_ship, |fit, _| (fit.dogma.module_state(mwd_module), fit.dogma.module_state(repair_module)))).await.flatten().expect("states after projection");
        assert_eq!((mwd_after, repair_after), (Some((true, false)), Some((true, true))));
        assert_original_generation_terminal(mwd_module, &mwd_generation);
        assert!(!repair_generation.load(Ordering::Relaxed) && crate::services::combat::state().active.get(&repair_module).is_some_and(|active| !active.forced_inactive && std::sync::Arc::ptr_eq(&active.stop, &repair_generation)));
        assert!(world.with(system, move |s| s.projections_on(receiver_ship).iter().any(|projection| projection.source_ship == source_ship && projection.source.item_id() == source_module && projection.effect_id == EFFECT_WARP_SCRAMBLE)).await.expect("projection"));
    };
    let result = crate::tests::catch_scenario(body).await;
    finish(&db, receiver, source, result).await;
}
