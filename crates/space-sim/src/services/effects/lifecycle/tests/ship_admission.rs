//! Real two-ship RPC regression: a busy hull and the economy lock do not
//! serialize another resident hull's module operations or reload completion.
use super::*;
use crate::services::effects::tests::fixture::{self, InSpace};
use crate::services::combat;
use infinity_core::consts::{CATEGORY_CHARGE, CATEGORY_MODULE, FLAG_CARGO, dogma::ATTR_RELOAD_TIME};
use crate::services::tests::fixture::ShipItemSpec;
use std::time::Duration;

async fn rpc(space: &mut InSpace, method: &str, args: &[Value]) {
    tokio::time::timeout(Duration::from_secs(5), fixture::dogma_call(&mut space.client, method, args))
        .await.expect("resident RPC waited for another hull or economy").expect("resident RPC");
}

async fn magazine(space: &InSpace, quantity: i64) {
    let (ship, module) = (space.fixture.ship, space.module);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let loaded = space.client.world.with(space.system, move |s| s.loaded_effective(ship, module)).await.flatten();
            if loaded.is_some_and(|(_, _, actual, _)| actual == quantity)
                && !combat::state().reloading.contains_key(&module) { break; }
            assert!(space.client.world.after(space.system, 100).await);
        }
    }).await.expect("real reload/cycle timer did not publish the magazine");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn resident_rpc_and_reload_timer_progress_while_other_ship_holds_economy_and_ship_lock() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let (module_type, effect_id, name, charge_type) = sde.types.iter()
        .filter(|module| module.published == Some(true) && module.category_id == Some(CATEGORY_MODULE))
        .find_map(|module| {
            let effect = module.effects().iter().find_map(|entry| {
                let effect = registry::resolve(&sde, entry.effect_id)?;
                matches!(effect.kind, EffectKind::FueledLocalRepair { layer: 0, .. })
                    .then_some((entry.effect_id, effect))
            })?;
            let charge = sde.types.iter().find(|charge| charge.published == Some(true)
                && charge.category_id == Some(CATEGORY_CHARGE)
                && combat::targeting_charges::compatible_charge(&sde, module.type_id, charge.type_id)
                && charge.volume.is_some_and(|volume| volume > 0.0
                    && module.capacity.unwrap_or(0.0).max(module.attribute(infinity_core::consts::dogma::ATTR_CAPACITY).unwrap_or(0.0)) >= 3.0 * volume))?;
            let name = sde.dogma.effect(effect.0)?.name.clone()?;
            Some((module.type_id, effect.0, name, charge.type_id))
        }).expect("published ancillary shield booster and three compatible charges");
    let extra = [ShipItemSpec { type_id: charge_type, flag_id: FLAG_CARGO, quantity: 3, singleton: false, online: false, attributes: &[] }];
    let mut a = fixture::in_space(&db, &sde, module_type, effect_id, &[(ATTR_RELOAD_TIME, 250.0)], &[], None, None).await;
    let world = a.client.world.clone();
    let mut b = fixture::in_space(&db, &sde, module_type, effect_id, &[(ATTR_RELOAD_TIME, 250.0)], &extra, Some(a.system), Some(&world)).await;
    let result = crate::tests::catch_scenario(async {
        let (ship, module) = (b.fixture.ship, b.module);
        let source = b.fixture.items[1];
        let economy = infinity_economy::market::lock().await;
        let same_ship = world.lock_ship(a.fixture.ship).await;
        let a_args = [Value::Int(a.module), Value::str(&name), Value::None, Value::Int(0)];
        let mut blocked = Box::pin(fixture::dogma_call(&mut a.client, "Activate", &a_args));
        assert!(tokio::time::timeout(Duration::from_millis(200), &mut blocked).await.is_err(), "same-ship activation bypassed S");
        assert!(!combat::state().active.contains_key(&a.module));

        rpc(&mut b, "LoadAmmo", &[Value::Int(ship), Value::Int(module), Value::list([Value::Int(source)]), Value::Int(ship)]).await;
        magazine(&b, 3).await;
        let args = [Value::Int(module), Value::str(&name), Value::None, Value::Int(100)];
        rpc(&mut b, "Activate", &args).await;
        magazine(&b, 2).await;
        assert!(combat::state().active.contains_key(&module), "B never ran a real charged cycle");
        rpc(&mut b, "Deactivate", &args[..2]).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while combat::state().active.contains_key(&module) { assert!(world.after(b.system, 100).await); }
        }).await.expect("deactivated cycle did not retire");
        rpc(&mut b, "TakeModuleOffline", &[Value::Int(ship), Value::Int(module)]).await;
        assert_eq!(world.with(b.system, move |s| s.with_combat_fit(ship, |fit, _, _| fit.dogma.module_state(module).map(|state| state.0))).await.flatten(), Some(Some(false)));
        let online_name = sde.dogma.effect(EFFECT_ONLINE as i32).and_then(|effect| effect.name.as_deref()).expect("online effect");
        // Online through Activate must dispatch before taking S, not re-enter it.
        rpc(&mut b, "Activate", &[Value::Int(module), Value::str(online_name)]).await;
        assert_eq!(world.with(b.system, move |s| s.with_combat_fit(ship, |fit, _, _| fit.dogma.module_state(module).map(|state| state.0))).await.flatten(), Some(Some(true)));
        rpc(&mut b, "UnloadAmmo", &[Value::Int(ship), Value::Int(module), Value::Int(ship)]).await;
        assert!(world.with(b.system, move |s| s.loaded_effective(ship, module)).await.flatten().is_none());
        let cargo = infinity_service::items::load_items(&db, &sde, infinity_storage::dao::items::loading::ItemQuery::LocationFlagTypeOwnerStack(ship, FLAG_CARGO, charge_type, b.fixture.character)).await.unwrap();
        assert_eq!(cargo.len(), 1);
        assert_eq!(cargo[0].quantity, 2, "one cycle consumed one charge; unload preserved the rest");
        rpc(&mut b, "LoadAmmo", &[Value::Int(ship), Value::Int(module), Value::list([Value::Int(cargo[0].item_id)]), Value::Int(ship)]).await;
        magazine(&b, 2).await;
        assert!(infinity_storage::dao::items::pending_reloads::for_ship(&db, ship).await.unwrap().is_empty(), "timer must consume the real reservation while E stays held");
        assert!(tokio::time::timeout(Duration::from_millis(100), &mut blocked).await.is_err(), "another hull's operations released A's S");
        drop(same_ship);
        tokio::time::timeout(Duration::from_secs(5), blocked).await.expect("same hull did not resume after S release").expect("A activation");
        drop(economy);
    }).await;
    fixture::teardown(&db, b).await;
    fixture::teardown(&db, a).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
