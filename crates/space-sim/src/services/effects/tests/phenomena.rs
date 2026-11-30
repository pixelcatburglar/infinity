//! Real uncharged Phenomena activation, sampled range pulses and fuel exhaustion.
//! Uses the loaded SDE, shared in-space fixtures and native dogmaIM activation;
//! short cycle/deadline overrides exercise the real scheduler, not a manual pulse.
use super::fixture;
use crate::services::combat::{self, Ctx, groups_health};
use crate::services::effects::{fitting, notify};
use crate::services::tests::fixture::{create_ship, cleanup_ship, ShipItemSpec, ShipLocation};
use infinity_core::consts::{dogma::*, CATEGORY_DRONE, CATEGORY_ENTITY, CATEGORY_FIGHTER, CATEGORY_MODULE, FLAG_CARGO, FLAG_HI_SLOT_FIRST};
use infinity_dogma::{Key, runtime::RuntimeReceiverKey};
use infinity_sde::Sde;
use marshal::Value;
use std::sync::{Arc, atomic::Ordering};

fn generators(sde: &Sde) -> Vec<i32> {
    let mut types: Vec<_> = sde.types.iter().filter(|ty| ty.published == Some(true)
        && ty.category_id == Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|effect| effect.effect_id == EFFECT_TITAN_EFFECT_GENERATOR))
        .map(|ty| ty.type_id).collect();
    types.sort_unstable();
    assert_eq!(types.len(), 4, "all published racial generators participate");
    types
}

async fn generator_space(db: &crate::db::Db, sde: &Arc<Sde>, ty: i32, cycles: i64, duration: f64, buff_duration: f64) -> fixture::InSpace {
    let data = sde.types.get(ty).unwrap();
    let fuel = ShipItemSpec { type_id: data.attribute(ATTR_CONSUMPTION_TYPE).unwrap() as i32,
        flag_id: FLAG_CARGO, quantity: data.attribute(ATTR_CONSUMPTION_QUANTITY).unwrap().ceil() as i64 * cycles,
        singleton: false, online: false, attributes: &[] };
    let duration_attr = sde.dogma.effect(EFFECT_TITAN_EFFECT_GENERATOR).unwrap().duration_attribute_id.unwrap();
    let mut space = fixture::in_space(db, sde, ty, EFFECT_TITAN_EFFECT_GENERATOR,
        &[(duration_attr, duration), (ATTR_BUFF_DURATION, buff_duration)], &[fuel], None, None).await;
    let ship = space.fixture.ship;
    // Freeze passive recharge, not the real activation's fitted discharge.
    fixture::gm_value(&mut space.client, ship, ATTR_RECHARGE_RATE, 1e15).await;
    space.client.login.role = 0;
    space
}

/// The producer's public completion notice follows its actor's actual landing.
async fn next_pulse(space: &mut fixture::InSpace, ty: i32, count: i64) -> Vec<(String, Vec<Value>)> {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut notices = Vec::new();
        while let Some((name, args)) = space.rx.recv().await {
            let pulse = name == "OnFleetBoosted";
            if pulse { assert_eq!(args, notify::command_burst_fleet_boosted(ty, count)); }
            notices.push((name, args));
            if pulse { return notices; }
        }
        panic!("producer disconnected before a successful pulse");
    }).await.expect("Phenomena pulse deadline")
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn all_generators_activate_without_fleet_or_charge_and_modify_real_ships() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    for ty in generators(&sde) {
        let mut space = generator_space(&db, &sde, ty, 2, 3_000.0, 8_000.0).await;
        let (system, ship, module, owner) = (space.system, space.fixture.ship, space.module, space.fixture.character);
        let world = space.client.world.clone();
        let hull = world.ball(system, ship).await.unwrap().type_id;
        let x = world.ball(system, ship).await.unwrap().pos[0];
        let other = create_ship(&db, hull, ShipLocation::Space { system }, &[]).await.unwrap();
        fixture::position(&db, other.ship, system, [x + 10_000.0, 0.0, 0.0]).await.unwrap();
        let free = create_ship(&db, hull, ShipLocation::Space { system }, &[]).await.unwrap();
        let free_id = free.ship;
        fixture::position(&db, free_id, system, [x + 20_000.0, 0.0, 0.0]).await.unwrap();
        fixture::admit(&db, &world, system, fixture::ball(free_id, hull, free.character, None, x + 20_000.0)).await;
        fixture::admit(&db, &world, system, fixture::ball(other.ship, hull, other.character, Some(other.character), x + 10_000.0)).await;
        let (other_tx, mut other_rx) = tokio::sync::mpsc::unbounded_channel();
        world.register_pilot(other.character, other_tx);
        // inventorycommon.const: groupAsteroidAngelCartelFrigate, groupSentryGun,
        // groupRogueDrone. The latter is an NPC hull, not a categoryDrone craft.
        let npc_types = [550, 287, 99].map(|group| sde.types.iter().find(|ty|
            ty.group_id == Some(group) && ty.category_id == Some(CATEGORY_ENTITY)
                && ty.attribute(ATTR_STRUCTURE_HP).is_some_and(|hp| hp > 0.0)).expect("native NPC type").type_id);
        let npc_ids = std::array::from_fn::<_, 3, _>(|_| crate::services::missions::NEXT_NPC_ID.fetch_add(1, Ordering::Relaxed));
        for (id, npc_ty) in npc_ids.into_iter().zip(npc_types) {
            fixture::admit_npc(&world, system, fixture::ball(id, npc_ty, 0, None, x + 30_000.0)).await;
        }
        let rejected = [CATEGORY_DRONE, CATEGORY_FIGHTER].map(|category| sde.types.iter()
            .find(|ty| ty.category_id == Some(category) && ty.published == Some(true)).unwrap().type_id);
        let rejected_ids = std::array::from_fn::<_, 2, _>(|_| crate::services::missions::NEXT_NPC_ID.fetch_add(1, Ordering::Relaxed));
        for (id, rejected_ty) in rejected_ids.into_iter().zip(rejected) {
            world.add_ship(system, fixture::ball(id, rejected_ty, owner, None, x + 40_000.0)).await.unwrap();
        }
        let result = crate::tests::catch_scenario(async {
            assert!(space.client.session.int("fleetid").is_none());
            let (requirements, discharge, capacity, tau, buffs, attributes) = world.with(system, move |s| s.with_combat_fit(ship, |fit, _, _| {
                assert!(fitting::hull_allowed(&fit.dogma, module));
                assert_eq!(fit.dogma.value(Key::Module(module), ATTR_MAX_RANGE), 20_000_000.0);
                let buffs: Vec<_> = ATTR_WARFARE_BUFF_IDS.iter().zip(ATTR_WARFARE_BUFF_VALUES).map(|(id, value)|
                    (fit.dogma.value(Key::Module(module), *id) as i32, fit.dogma.value(Key::Module(module), value))).collect();
                assert!(buffs.iter().all(|(id, value)| *id > 0 && *value != 0.0));
                let mut attributes: Vec<_> = buffs.iter().flat_map(|(id, _)| fit.dogma.sde().dbuffs.get(*id).unwrap().modifiers.iter())
                    .filter(|row| row.modifier.func == "ItemModifier")
                    .map(|row| row.modifier.modified).collect();
                attributes.sort_unstable(); attributes.dedup();
                assert!(!attributes.is_empty(), "real ship-level modifier consumer");
                (fit.dogma.value(Key::Module(module), ATTR_CONSUMPTION_QUANTITY).ceil() as i64,
                    fit.dogma.value(Key::Module(module), ATTR_CAPACITOR_NEED),
                    fit.dogma.value(Key::Ship, ATTR_CAPACITOR_CAPACITY), fit.dogma.value(Key::Ship, ATTR_RECHARGE_RATE), buffs, attributes)
            })).await.flatten().unwrap();
            let recipients = [ship, free_id, other.ship, npc_ids[0], npc_ids[1]];
            let watched = attributes.clone();
            let before = world.with(system, move |s| recipients.map(|id| s.with_combat_fit(id, |fit, key, _|
                watched.iter().map(|attr| fit.dogma.value(key, *attr)).collect::<Vec<_>>()).unwrap())).await.unwrap();
            let cx = Ctx { db: db.clone(), world: world.clone(), notify: space.client.notify_tx.clone(), char_id: owner, ship_id: ship, system_id: system };
            assert!(groups_health::drain_capacitor(&cx, capacity, tau, capacity * 0.75));
            let cap_before = groups_health::capacitor_snapshot(&db, &world, system, ship).await.unwrap().unwrap().level;
            let stack = space.fixture.items[1];
            let mut items = infinity_service::items::load_items(&db, &sde, infinity_storage::dao::items::loading::ItemQuery::Id(stack)).await.unwrap();
            let original = items[0].quantity;
            let name = fixture::effect_name(&sde, EFFECT_TITAN_EFFECT_GENERATOR);
            fixture::dogma_call(&mut space.client, "Activate", &[Value::Int(module), Value::str(&name), Value::Int(npc_ids[2]), Value::Int(0)]).await.unwrap();
            let notices = next_pulse(&mut space, ty, recipients.len() as i64).await;
            assert!(crate::services::crimewatch::weapons_timer(owner).is_some());
            let cap_after = groups_health::capacitor_snapshot(&db, &world, system, ship).await.unwrap().unwrap().level;
            assert!((cap_before - cap_after - discharge).abs() < 0.1, "one effective capacitor debit");
            let (states, values, rejected_states, loaded) = world.with(system, move |s| (
                recipients.map(|id| s.runtime_collection_state(RuntimeReceiverKey::Ship(id))),
                recipients.map(|id| s.with_combat_fit(id, |fit, key, _| attributes.iter().map(|attr| fit.dogma.value(key, *attr)).collect::<Vec<_>>()).unwrap()),
                [npc_ids[2], rejected_ids[0], rejected_ids[1]].map(|id| s.runtime_collection_state(RuntimeReceiverKey::Ship(id))),
                s.loaded_effective(ship, module))).await.unwrap();
            assert!(loaded.is_none(), "no ammunition slot materialized");
            for (index, state) in states.iter().enumerate() {
                for (id, value) in &buffs { assert!(state.iter().any(|(actual, output, _)| actual == id && output == value)); }
                assert_ne!(values[index], before[index], "actual recipient attributes change");
            }
            assert!(rejected_states.iter().all(Vec::is_empty), "sentry, drone and fighter are not ships");
            assert!(notices.iter().any(|(name, args)| name == "OnDbuffUpdated" && args == &notify::command_burst_dbuff_updated(ship, &states[0])));
            assert!(std::iter::from_fn(|| other_rx.try_recv().ok()).any(|(name, args)| name == "OnDbuffUpdated" && args == notify::command_burst_dbuff_updated(other.ship, &states[2])));
            items = world.with(system, move |s| { s.project_cargo(ship, &mut items).unwrap(); items }).await.unwrap();
            assert_eq!(items[0].quantity, original - requirements, "one effective isotope debit");
            world.flush_positions().await.unwrap();
            let row = db.query_one("SELECT quantity,owner_id,location_id FROM game.items WHERE item_id=$1", &[&stack]).await.unwrap();
            assert_eq!(row.get::<_, i64>("quantity"), original - requirements);
            assert_eq!(row.get::<_, i64>("owner_id"), owner);
            assert_eq!(row.get::<_, i64>("location_id"), ship);
            assert_eq!(db.query_one("SELECT count(*) AS count FROM game.module_charges WHERE ship_id=$1", &[&ship]).await.unwrap().get::<_, i64>("count"), 0);
        }).await;
        for id in npc_ids.into_iter().chain(rejected_ids) { world.remove_ball(system, id).await; }
        cleanup_ship(&db, Some(&world), free).await.unwrap();
        cleanup_ship(&db, Some(&world), other).await.unwrap();
        fixture::teardown(&db, space).await;
        if let Err(panic) = result { std::panic::resume_unwind(panic); }
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn pulses_resample_range_survive_source_exit_and_refuse_unfunded_repeat() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let ty = generators(&sde)[0];
    let mut space = generator_space(&db, &sde, ty, 2, 4_000.0, 12_000.0).await;
    let (system, ship, module) = (space.system, space.fixture.ship, space.module);
    let world = space.client.world.clone();
    let source = world.ball(system, ship).await.unwrap();
    let near = create_ship(&db, source.type_id, ShipLocation::Space { system }, &[]).await.unwrap();
    let far = create_ship(&db, source.type_id, ShipLocation::Space { system }, &[]).await.unwrap();
    fixture::position(&db, near.ship, system, [source.pos[0] + 1e6, 0.0, 0.0]).await.unwrap();
    fixture::position(&db, far.ship, system, [source.pos[0] + 40e6, 0.0, 0.0]).await.unwrap();
    for (f, offset) in [(&near, 1e6), (&far, 40e6)] {
        fixture::admit(&db, &world, system, fixture::ball(f.ship, source.type_id, f.character, Some(f.character), source.pos[0] + offset)).await;
    }
    let result = crate::tests::catch_scenario(async {
        let (near_id, far_id) = (near.ship, far.ship);
        let name = fixture::effect_name(&sde, EFFECT_TITAN_EFFECT_GENERATOR);
        fixture::dogma_call(&mut space.client, "Activate", &[Value::Int(module), Value::str(&name), Value::None, Value::Int(100)]).await.unwrap();
        next_pulse(&mut space, ty, 2).await;
        let first = world.with(system, move |s| {
            assert!(s.runtime_collection_state(RuntimeReceiverKey::Ship(far_id)).is_empty());
            s.runtime_collection_state(RuntimeReceiverKey::Ship(near_id))
        }).await.unwrap();
        assert_eq!(first.len(), 4);
        let near_position = [source.pos[0] + 40e6, 0.0, 0.0];
        let far_position = [source.pos[0] + 1e6, 0.0, 0.0];
        world.with(system, move |s| {
            s.set_ball_position(near_id, near_position, |_, _| true);
            s.set_ball_position(far_id, far_position, |_, _| true);
        }).await;
        assert!(world.after(system, 1_200).await);
        let retained = first.clone();
        world.with(system, move |s| {
            assert_eq!(s.runtime_collection_state(RuntimeReceiverKey::Ship(near_id)), retained, "leaving range does not revoke the pulse");
            assert!(s.runtime_collection_state(RuntimeReceiverKey::Ship(far_id)).is_empty(), "entering range waits for the next pulse");
        }).await.unwrap();
        next_pulse(&mut space, ty, 2).await;
        let second = world.with(system, move |s| s.runtime_collection_state(RuntimeReceiverKey::Ship(far_id))).await.unwrap();
        assert_eq!(second.len(), 4);
        assert!(second.iter().all(|(_, _, expiry)| *expiry > first[0].2));
        let cap_before = groups_health::capacitor_snapshot(&db, &world, system, ship).await.unwrap().unwrap().level;
        let shortage = vec![Value::str(infinity_core::messages::MSG_CUSTOM_NOTIFY), Value::dict([("notify", Value::unicode(infinity_core::messages::effects::INSUFFICIENT_FUEL))])];
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while let Some((event, args)) = space.rx.recv().await {
                assert_ne!(event, "OnFleetBoosted", "the unfunded third cycle cannot pulse");
                if event == "OnEffectMessage" && args == shortage { return; }
            }
            panic!("producer disconnected before fuel refusal");
        }).await.expect("unfunded repeat deadline");
        assert!(world.after(system, 300).await);
        assert!(!combat::state().active.contains_key(&module));
        let cap_after = groups_health::capacitor_snapshot(&db, &world, system, ship).await.unwrap().unwrap().level;
        assert!((cap_before - cap_after).abs() < 0.1, "shortage refunds the precharge");
        let stack = space.fixture.items[1];
        let items = infinity_service::items::load_items(&db, &sde, infinity_storage::dao::items::loading::ItemQuery::Id(stack)).await.unwrap();
        let remaining = world.with(system, move |s| { let mut items = items; s.project_cargo(ship, &mut items).unwrap(); items }).await.unwrap();
        assert!(remaining.is_empty(), "exactly two isotope requirements were consumed");
        world.flush_positions().await.unwrap();
        assert!(db.query_opt("SELECT item_id FROM game.items WHERE item_id=$1", &[&stack]).await.unwrap().is_none(), "shared checkpoint retires the exhausted real stack");
        world.remove_ball(system, ship).await.unwrap();
        let expected = second.clone();
        world.with(system, move |s| {
            assert_eq!(s.runtime_collection_state(RuntimeReceiverKey::Ship(far_id)), expected, "source exit keeps landed buffs");
        }).await.unwrap();
        assert!(world.after(system, 10_000).await);
        world.with(system, move |s| {
            assert!(s.runtime_collection_state(RuntimeReceiverKey::Ship(near_id)).is_empty());
            assert!(s.runtime_collection_state(RuntimeReceiverKey::Ship(far_id)).is_empty());
        }).await.unwrap();
    }).await;
    cleanup_ship(&db, Some(&world), near).await.unwrap();
    cleanup_ship(&db, Some(&world), far).await.unwrap();
    fixture::teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn real_activation_rejects_wrong_generator_hull_and_uncharged_ordinary_burst() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let burst = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|effect| effect.effect_id == EFFECT_COMMAND_BURST_ARMOR)).unwrap().type_id;
    let mut space = fixture::in_space(&db, &sde, burst, EFFECT_COMMAND_BURST_ARMOR, &[], &[], None, None).await;
    let result = crate::tests::catch_scenario(async {
        let ship = space.fixture.ship;
        let cap_before = groups_health::capacitor_snapshot(&db, &space.client.world, space.system, ship).await.unwrap().unwrap().level;
        let name = fixture::effect_name(&sde, EFFECT_COMMAND_BURST_ARMOR);
        let Err(infinity_service::call::CallError::User { msg, .. }) = fixture::dogma_call(&mut space.client, "Activate", &[Value::Int(space.module), Value::str(&name), Value::None, Value::Int(0)]).await else { panic!("ordinary burst admitted without ammunition") };
        assert_eq!(msg, infinity_core::messages::MSG_NO_CHARGES);
        let mut refused_hull = false;
        for (index, generator_type) in generators(&sde).into_iter().enumerate() {
            let module = fixture::item(&db, generator_type, space.fixture.character, ship, FLAG_HI_SLOT_FIRST + 1 + index as i32, 1, true, true).await.unwrap();
            let skills = infinity_social::skills::requirements::requirements(&sde, generator_type).collect();
            let owner = space.fixture.character;
            crate::services::skills::gm::apply(&mut space.client, owner, infinity_social::skills::gm::Change::Set(skills)).await.unwrap();
            fixture::publish_fit(&db, &space.client.world, space.system, owner, ship).await;
            let allowed = space.client.world.with(space.system, move |s| s.with_combat_fit(ship,
                |fit, _, _| fitting::hull_allowed(&fit.dogma, module))).await.flatten().unwrap();
            if allowed { continue; }
            let name = fixture::effect_name(&sde, EFFECT_TITAN_EFFECT_GENERATOR);
            let Err(infinity_service::call::CallError::User { msg, dict }) = fixture::dogma_call(&mut space.client, "Activate", &[Value::Int(module), Value::str(&name), Value::None, Value::Int(0)]).await else { panic!("generator admitted on an ineligible hull") };
            assert_eq!(msg, infinity_core::messages::MSG_CUSTOM_NOTIFY);
            assert!(dict.iter().any(|(key, value)| key == "notify" && *value == Value::unicode(infinity_core::messages::fitting::HULL)));
            refused_hull = true;
            break;
        }
        assert!(refused_hull, "the SDE supplies a generator ineligible on the ordinary-burst hull");
        let cap_after = groups_health::capacitor_snapshot(&db, &space.client.world, space.system, ship).await.unwrap().unwrap().level;
        assert_eq!(cap_after, cap_before, "both refusals precede any resource debit");
        assert!(space.client.world.with(space.system, move |s| s.runtime_collection_state(RuntimeReceiverKey::Ship(ship))).await.unwrap().is_empty());
    }).await;
    fixture::teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
