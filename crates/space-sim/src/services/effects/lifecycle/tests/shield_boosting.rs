//! Player activation, actual local shield repair and charge/capacitor retirement.
use crate::services::effects::tests::{active_flow::*, fixture};
use crate::services::{combat, tests::fixture::ShipItemSpec};
use infinity_core::consts::{CATEGORY_MODULE, FLAG_CARGO, GROUP_CAPACITOR_BOOSTER_CHARGE, dogma::*};
use marshal::Value;

async fn shield_flow(fueled: bool) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let effect = if fueled { EFFECT_FUELED_SHIELD_BOOSTING } else { EFFECT_SHIELD_BOOSTING };
    let module_type = sde.types.iter().filter(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|fx| fx.effect_id == effect))
        .min_by(|a, b| a.attribute(ATTR_SHIELD_BONUS).unwrap_or(f64::MAX).total_cmp(&b.attribute(ATTR_SHIELD_BONUS).unwrap_or(f64::MAX)))
        .expect("published shield booster").type_id;
    let charge = sde.types.iter().filter(|ty| ty.published == Some(true) && ty.group_id == Some(GROUP_CAPACITOR_BOOSTER_CHARGE))
        .min_by(|a, b| a.volume.unwrap_or(f64::MAX).total_cmp(&b.volume.unwrap_or(f64::MAX)))
        .expect("small capacitor charge").type_id;
    let extra = if fueled { vec![ShipItemSpec { type_id: charge, flag_id: FLAG_CARGO, quantity: 2, singleton: false, online: false, attributes: &[] }] } else { Vec::new() };
    let mut space = fixture::in_space(&db, &sde, module_type, effect, &[(ATTR_CAPACITOR_NEED, 100.0), (ATTR_RELOAD_TIME, 1_000.0)], &extra, None, None).await;
    let result = crate::tests::catch_scenario(async {
        let ship = space.fixture.ship;
        fixture::gm_value(&mut space.client, ship, ATTR_SHIELD_CAPACITY, 1e6).await;
        fixture::gm_value(&mut space.client, ship, ATTR_SHIELD_RECHARGE_RATE, 1e30).await;
        fixture::gm_value(&mut space.client, ship, ATTR_RECHARGE_RATE, 1e30).await;
        space.client.login.role = 0;
        assert!(space.client.world.with(space.system, move |s| s.set_condition_fraction_mask(ship, 1, 0.5)).await.unwrap());
        if fueled {
            let cargo = space.fixture.items.iter().copied().find(|id| *id != space.module).expect("cargo charge");
            combat::targeting_charges::load_ammo_core(&mut space.client, ship, vec![space.module], vec![cargo], Some(ship)).await.expect("load ancillary charges");
            tokio::time::timeout(std::time::Duration::from_secs(20), async {
                loop {
                    let module = space.module;
                    let ready = space.client.world.with(space.system, move |s| s.loaded_effective(ship, module).is_some_and(|v| v.1 == charge && v.2 == 2 && !v.3)).await.unwrap();
                    if ready && !crate::services::combat::state().reloading.contains_key(&module) { break; }
                    assert!(space.client.world.after(space.system, 100).await);
                }
            }).await.expect("loaded ancillary magazine");
            empty_capacitor(&space).await;
        }
        let amount = fixture::fitted_attr(&mut space.client, space.module, ATTR_SHIELD_BONUS).await;
        let _ = drain(&mut space);
        let owner = space.fixture.character;
        let (scene_tx, mut scene_rx) = tokio::sync::mpsc::unbounded_channel();
        space.client.world.observe(space.system, space.fixture.character, ship, scene_tx).await.unwrap();
        start(&mut space, effect).await;
        let events = events_until(&mut space, |events| macs(events, owner).iter().filter(|r| r.0 == ship && r.1 == i64::from(ATTR_SHIELD_CHARGE)).count() >= 2).await;
        let repairs: Vec<_> = macs(&events, owner).into_iter().filter(|r| r.0 == ship && r.1 == i64::from(ATTR_SHIELD_CHARGE)).collect();
        assert_eq!(repairs.len(), 2, "one HP notification per repair cycle");
        for row in &repairs { assert!((row.3 - row.2 - amount).abs() < 1e-6, "shield charge must be absolute remaining HP: {row:?}"); }
        if fueled {
            let quantities: Vec<_> = events.iter().filter(|(name, _)| name == "OnModuleAttributeChanges")
                .flat_map(|(_, args)| args.first().and_then(Value::items).unwrap_or(&[]))
                .filter_map(|change| {
                    let row = change.items()?;
                    let key = row.get(2)?.items()?;
                    (key.first() == Some(&Value::Int(ship)) && row.get(3)?.as_int()? == i64::from(ATTR_QUANTITY))
                        .then(|| (row[6].clone(), row[5].clone()))
                }).collect();
            assert_eq!(quantities.len(), 2, "each charged repair must consume and publish one round");
            assert_eq!(quantities[0].1, quantities[1].0, "charge depletion must be continuous");
            let module = space.module;
            assert!(space.client.world.with(space.system, move |s| s.loaded_effective(ship, module).is_none_or(|view| view.2 == 0)).await.unwrap());
        }
        assert!(ordered(&events, space.module, i64::from(effect), 1));
        let latest = repairs.last().unwrap().3;
        assert!((fixture::fitted_attr(&mut space.client, ship, ATTR_SHIELD_CHARGE).await - latest).abs() < 1e-6, "ShipGetInfo must agree with actual repaired HP");
        if fueled {
            retired(&space).await;
            let end = drain(&mut space);
            assert!(end.iter().any(|(name, args)| name == "OnEffectMessage" && args.first() == Some(&Value::str("NotEnoughCharge"))), "empty magazine must fall back to capacitor and stop when empty");
            assert!(macs(&end, owner).iter().all(|r| r.1 != i64::from(ATTR_SHIELD_CHARGE)), "empty ancillary must not repair without capacitor");
            let module = space.module;
            assert!(space.client.world.with(space.system, move |s| s.loaded_empty_proof(ship, module)).await.unwrap());
            tokio::time::timeout(std::time::Duration::from_secs(20), async {
                while crate::services::combat::state().reloading.contains_key(&module) {
                    assert!(space.client.world.after(space.system, 100).await);
                }
            }).await.expect("ancillary automatic reload precheck completed");
            // An empty ancillary is not a mandatory-charge weapon: with
            // energy available it continues to repair and pays capacitor.
            crate::services::combat::groups_health::inject(&db, &space.client.world, space.system, ship, 1_000.0).await.unwrap();
            let _ = drain(&mut space);
            start(&mut space, effect).await;
            let fallback = events_until(&mut space, |events| macs(events, owner).iter().filter(|r| r.0 == ship && r.1 == i64::from(ATTR_SHIELD_CHARGE)).count() >= 2).await;
            let fallback_rows = macs(&fallback, owner);
            assert_eq!(fallback_rows.iter().filter(|r| r.0 == ship && r.1 == i64::from(ATTR_CHARGE) && r.3 < r.2).count(), 2, "uncharged ancillary must pay for each repair");
            for row in fallback_rows.iter().filter(|r| r.0 == ship && r.1 == i64::from(ATTR_SHIELD_CHARGE)) {
                assert!((row.3 - row.2 - amount).abs() < 1e-6);
            }
            stop(&mut space, effect).await;
            let _ = drain(&mut space);
            assert!(space.client.world.after(space.system, 2_000).await);
            assert!(macs(&drain(&mut space), owner).iter().all(|r| r.1 != i64::from(ATTR_SHIELD_CHARGE)), "ancillary manual stop must end repairs");
        } else {
            stop(&mut space, effect).await;
            let stop_events = drain(&mut space);
            assert!(stop_events.iter().any(|(name, args)| name == "OnGodmaShipEffect" && args.first() == Some(&Value::Int(space.module)) && args.get(3).and_then(Value::as_int) == Some(0)));
            assert!(space.client.world.after(space.system, 2_000).await);
            assert!(macs(&drain(&mut space), owner).iter().all(|r| r.1 != i64::from(ATTR_SHIELD_CHARGE)), "manual stop must end repair cycles");
            empty_capacitor(&space).await;
            let before = fixture::fitted_attr(&mut space.client, ship, ATTR_SHIELD_CHARGE).await;
            start(&mut space, effect).await;
            retired(&space).await;
            assert!((fixture::fitted_attr(&mut space.client, ship, ATTR_SHIELD_CHARGE).await - before).abs() < 1e-6, "failed capacitor payment must not repair");
        }
        assert!(space.client.world.after(space.system, 1_000).await);
        let mut hud = Vec::new();
        while let Ok(delivery) = scene_rx.try_recv() {
            let crate::space::SceneDelivery::Destiny(batch) = delivery else { continue };
            for event in batch.events() {
                let Some(parts) = event.items() else { continue };
                let Some(call) = parts.get(1).and_then(Value::items) else { continue };
                if call.first() != Some(&Value::str("OnDamageStateChange")) { continue; }
                let args = call.get(1).and_then(Value::items).expect("damage arguments");
                if args.first() == Some(&Value::Int(ship)) { hud.push(args[1].clone()); }
            }
        }
        assert!(hud.len() >= 2, "real scene observer must receive repaired shield state");
        let final_hp = fixture::fitted_attr(&mut space.client, ship, ATTR_SHIELD_CHARGE).await;
        let state = hud.last().unwrap().items().expect("three-layer damage state");
        let shield = state[0].items().expect("shield recharge tuple")[0].as_float().unwrap();
        assert!((shield - final_hp / 1e6).abs() < 1e-10, "scene HUD fraction must match the actual repaired HP");
    }).await;
    fixture::teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn shield_booster_repairs_repeats_stops_and_refuses_empty_capacitor() { shield_flow(false).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn ancillary_shield_repairs_without_capacitor_until_charges_run_out() { shield_flow(true).await; }
